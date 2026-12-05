use super::configs::auto_rotate_notify_file;
use super::configs::compact_checkin_logs_at;
use super::configs::default_checkin_config;
use super::configs::legacy_default_checkin_config;
use super::configs::load_checkin_config_at;
use super::configs::load_rate_limit_config_at;
use super::configs::load_travel_config_at;
use super::configs::merge_checkin_config;
use super::configs::normalize_checkin_logs;
use super::configs::parse_clock;
use super::configs::resolve_checkin_config;
use super::configs::resolve_travel_config;
use super::configs::save_rate_limit_config_at;
use super::configs::set_rate_limit_hook_opt_out_at;
use super::configs::try_consume_rotate_notify_at;
use super::configs::ROTATE_NOTIFY_DAILY_LIMIT;
use super::configs::ROTATE_NOTIFY_FILE_NAME;
use super::failure::classify_body;
use super::failure::diagnostic_summary;
use super::failure::failure_response;
use super::failure::failure_response_with_auth;
use super::failure::is_html_failure;
use super::failure::sanitize_error_payload;
use super::failure::strip_markup;
use super::failure::user_message_for_body;
use super::failure::FailureKind;
use super::failure::DIAGNOSTIC_LIMIT;
use super::failure::FAILURE_KIND_FIELD;
use super::failure::HTTP_STATUS_FIELD;
use super::http::http_client_builder;
use super::http::http_request;
use super::http::is_route_missing;
use super::http::normalize_error_body;
use super::http::DEFAULT_HTTP_USER_AGENT;
use super::paths::dev_home_dir_at;
use super::paths::is_sandboxed_home;
use super::paths::rate_limit_config_file;
use super::paths::workbuddy_exe_cache_file;
use super::paths::DEV_SANDBOX_DIR_NAME;
use super::store::codebuddy_cn_app_cache_file;
use super::store::codebuddy_ide_app_cache_file;
use super::store::parse_codebuddy_cn_app_cache_json;
use super::store::parse_workbuddy_exe_cache_json;
use super::store::parse_workbuddy_exe_cache_json_for;
use super::store::upsert_workbuddy_exe_cache_json;
use super::CHECKIN_LOG_KEEP_DAYS;
use super::CHECKIN_LOG_MAX_RECORDS;
use super::KEEPALIVE_DEFAULT_DAYS;
use super::KEEPALIVE_POLICY_VERSION;
use super::KEEPALIVE_POLICY_VERSION_FIELD;
use super::KEEPALIVE_SHARD_DAYS_DEFAULT;
use crate::modules::variant::WbVariant;
use chrono::{Local, TimeZone};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// 回归 issue #94：网关 401 返回的整页 HTML 要归一化为可读信息，
/// 不能把 `<html>…` 原样塞进通知与界面卡片。
#[test]
fn normalize_error_body_extracts_html_title() {
    let html = "<html>\n<head><title>401 Authorization Required</title></head>\n\
                <body>\n<center><h1>401 Authorization Required</h1></center>\n\
                <hr><center>openresty</center>\n</body>\n</html>\n";
    assert_eq!(
        normalize_error_body(html),
        "服务端返回 HTML 错误页：401 Authorization Required"
    );

    assert_eq!(
        normalize_error_body("<!DOCTYPE html><html><body>boom</body></html>"),
        "服务端返回 HTML 错误页（无标题）"
    );

    // 非 HTML 错误体保持原有截断行为。
    let plain = "plain gateway error";
    assert_eq!(normalize_error_body(plain), plain);
    let long = "x".repeat(600);
    assert_eq!(normalize_error_body(&long).chars().count(), 500);
}

fn local_timestamp_ms(year: i32, month: u32, day: u32, hour: u32) -> i64 {
    Local
        .with_ymd_and_hms(year, month, day, hour, 0, 0)
        .single()
        .expect("test timestamp must be unambiguous")
        .timestamp_millis()
}

#[test]
fn auto_checkin_defaults_disabled_and_preserves_legacy_fields() {
    let cfg = default_checkin_config();
    assert_eq!(cfg.get("enabled").and_then(Value::as_bool), Some(false));
    assert_eq!(cfg["excluded_account_ids"], json!([]));
    assert_eq!(cfg.get("start_hour").and_then(Value::as_i64), Some(6));
    assert_eq!(cfg.get("end_hour").and_then(Value::as_i64), Some(12));

    // 历史默认仍保留开启，供已有用户在读取路径上沿用。
    let legacy = legacy_default_checkin_config();
    assert_eq!(legacy.get("enabled").and_then(Value::as_bool), Some(true));
    assert_eq!(
        legacy.get("lazy_refresh_hours").and_then(Value::as_i64),
        Some(24)
    );
}

#[test]
fn auto_checkin_exclusions_survive_config_roundtrip_and_global_toggle() {
    let cfg = merge_checkin_config(&json!({
        "enabled": true,
        "excluded_account_ids": ["account-b", "account-a", "account-b", "", "  ", null, 42],
        "checkin_start": "9:5",
        "checkin_end": "12:00",
        "keepalive_days": 7
    }));
    assert_eq!(
        cfg["excluded_account_ids"],
        json!(["account-b", "account-a"])
    );
    let serialized = serde_json::to_string(&cfg).unwrap();
    let mut reloaded: Value = serde_json::from_str(&serialized).unwrap();
    assert_eq!(merge_checkin_config(&reloaded), cfg);
    reloaded["enabled"] = json!(false);
    let disabled = merge_checkin_config(&reloaded);
    assert_eq!(
        disabled["excluded_account_ids"],
        cfg["excluded_account_ids"]
    );
    assert_eq!(disabled["checkin_start"], "09:05");
    assert_eq!(disabled["keepalive_days"], 7);
}

#[test]
fn auto_checkin_legacy_or_invalid_exclusions_default_to_empty() {
    assert_eq!(
        merge_checkin_config(&json!({}))["excluded_account_ids"],
        json!([])
    );
    for invalid in [
        json!(null),
        json!(true),
        json!("account-a"),
        json!({"id": "account-a"}),
    ] {
        assert_eq!(
            merge_checkin_config(&json!({"excluded_account_ids": invalid}))["excluded_account_ids"],
            json!([])
        );
    }
}

#[test]
fn auto_checkin_exclusions_survive_usage_trace_defaults() {
    let input = json!({"excluded_account_ids": ["account-a", "account-a", null]});
    for existing_install in [false, true] {
        let resolved = resolve_checkin_config(Some(&input), existing_install);
        assert_eq!(resolved["enabled"], json!(existing_install));
        assert_eq!(resolved["excluded_account_ids"], json!(["account-a"]));
        // 保存已解析配置后，新老安装均保留开关状态和账号排除列表。
        assert_eq!(merge_checkin_config(&resolved), resolved);
    }
}

#[test]
fn checkin_default_follows_usage_trace() {
    // 全新安装（无配置文件、无签到日志）：默认关闭。
    let fresh = resolve_checkin_config(None, false);
    assert_eq!(fresh.get("enabled").and_then(Value::as_bool), Some(false));

    // 已有用户（签到日志即使用痕迹）：沿用历史默认开启，升级不改状态。
    let existing = resolve_checkin_config(None, true);
    assert_eq!(existing.get("enabled").and_then(Value::as_bool), Some(true));
    // 痕迹只影响 enabled，其余字段仍与默认一致。
    assert_eq!(
        existing.get("lazy_refresh_hours").and_then(Value::as_i64),
        Some(24)
    );
    assert_eq!(existing.get("checkin_start"), Some(&json!("")));

    // 显式值优先于痕迹。
    for existing_install in [false, true] {
        let off = resolve_checkin_config(Some(&json!({"enabled": false})), existing_install);
        assert_eq!(off.get("enabled").and_then(Value::as_bool), Some(false));
        let on = resolve_checkin_config(Some(&json!({"enabled": true})), existing_install);
        assert_eq!(on.get("enabled").and_then(Value::as_bool), Some(true));
    }
}

#[test]
fn load_checkin_config_uses_usage_trace_files() {
    let dir = std::env::temp_dir().join(format!(
        "workbuddy-shift-checkin-config-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("auto_checkin_config.json");
    let logs_path = dir.join("auto_checkin_logs.json");

    // 两者皆无 → 全新安装，默认关闭。
    assert_eq!(
        load_checkin_config_at(&config_path, &logs_path)
            .get("enabled")
            .and_then(Value::as_bool),
        Some(false)
    );

    // 只有签到日志（使用痕迹）→ 已有用户，保持开启。
    std::fs::write(&logs_path, "[]").unwrap();
    assert_eq!(
        load_checkin_config_at(&config_path, &logs_path)
            .get("enabled")
            .and_then(Value::as_bool),
        Some(true)
    );

    // 显式保存的 false 覆盖痕迹。
    std::fs::write(&config_path, "{\"enabled\": false}").unwrap();
    assert_eq!(
        load_checkin_config_at(&config_path, &logs_path)
            .get("enabled")
            .and_then(Value::as_bool),
        Some(false)
    );

    // 配置文件损坏但存在 → 仍按已有用户处理（不因损坏而改状态）。
    std::fs::remove_file(&logs_path).unwrap();
    std::fs::write(&config_path, "not-json").unwrap();
    assert_eq!(
        load_checkin_config_at(&config_path, &logs_path)
            .get("enabled")
            .and_then(Value::as_bool),
        Some(true)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn travel_default_follows_usage_trace() {
    // 全新安装默认关闭，已有用户（旅行缓存痕迹）沿用开启。
    assert_eq!(
        resolve_travel_config(None, false)
            .get("enabled")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        resolve_travel_config(None, true)
            .get("enabled")
            .and_then(Value::as_bool),
        Some(true)
    );

    // 显式值优先；非法值回落基线。
    assert_eq!(
        resolve_travel_config(Some(&json!({"enabled": false})), true)
            .get("enabled")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        resolve_travel_config(Some(&json!({"enabled": true})), false)
            .get("enabled")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        resolve_travel_config(Some(&json!({"enabled": "no"})), false)
            .get("enabled")
            .and_then(Value::as_bool),
        Some(false)
    );
}

#[test]
fn load_travel_config_uses_usage_trace_files() {
    let dir = std::env::temp_dir().join(format!(
        "workbuddy-shift-travel-config-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("auto_travel_config.json");
    let cache_path = dir.join("travel_cache.json");

    // 两者皆无 → 全新安装，默认关闭。
    assert_eq!(
        load_travel_config_at(&config_path, &cache_path)
            .get("enabled")
            .and_then(Value::as_bool),
        Some(false)
    );

    // 只有旅行缓存（使用痕迹）→ 已有用户，保持开启。
    std::fs::write(&cache_path, "{}").unwrap();
    assert_eq!(
        load_travel_config_at(&config_path, &cache_path)
            .get("enabled")
            .and_then(Value::as_bool),
        Some(true)
    );

    // 显式保存的 false 覆盖痕迹。
    std::fs::write(&config_path, "{\"enabled\": false}").unwrap();
    assert_eq!(
        load_travel_config_at(&config_path, &cache_path)
            .get("enabled")
            .and_then(Value::as_bool),
        Some(false)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn auto_checkin_explicit_value_wins_and_invalid_value_uses_default() {
    // 保存路径（以新默认值为基线）：显式值原样保留，缺失/非法才回落默认。
    let enabled = merge_checkin_config(&json!({"enabled": true, "keepalive_days": 7}));
    assert_eq!(enabled.get("enabled").and_then(Value::as_bool), Some(true));
    assert_eq!(
        enabled.get("keepalive_days").and_then(Value::as_i64),
        Some(7)
    );

    let disabled = merge_checkin_config(&json!({"enabled": false, "keepalive_days": 7}));
    assert_eq!(
        disabled.get("enabled").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        disabled.get("keepalive_days").and_then(Value::as_i64),
        Some(7)
    );

    let corrupt = merge_checkin_config(&json!({"enabled": "no", "lazy_refresh_hours": null}));
    assert_eq!(corrupt.get("enabled").and_then(Value::as_bool), Some(false));
    assert_eq!(
        corrupt.get("lazy_refresh_hours").and_then(Value::as_i64),
        Some(24)
    );
}

/// 保活政策从「0 = 每天全量」改成「0 = 关闭」后的**读路径迁移**。
///
/// 三条硬约束：只改内存不写盘、没有版本号的 0 才按旧语义迁移、带版本号的 0 一个字节不改。
#[test]
fn keepalive_policy_migration_only_touches_memory() {
    let dir = std::env::temp_dir().join(format!(
        "workbuddy-shift-keepalive-migration-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let config_path = dir.join("auto_checkin_config.json");
    let logs_path = dir.join("auto_checkin_logs.json");

    // 0.7.4 及更早写下的文件：`keepalive_days: 0` 且没有版本号 → 旧语义（每天全量轮换）
    // → 在内存里按新默认 7 天解释，且**不写盘**。
    std::fs::write(&config_path, r#"{"enabled": true, "keepalive_days": 0}"#).unwrap();
    let before = std::fs::read(&config_path).unwrap();
    let migrated = load_checkin_config_at(&config_path, &logs_path);
    assert_eq!(
        migrated.get("keepalive_days").and_then(Value::as_i64),
        Some(7),
        "旧版的 0 必须迁移成新默认 7 天：{migrated}"
    );
    assert_eq!(
        migrated
            .get(KEEPALIVE_POLICY_VERSION_FIELD)
            .and_then(Value::as_i64),
        Some(KEEPALIVE_POLICY_VERSION),
        "读出来的配置必须带上新版本号：{migrated}"
    );
    assert_eq!(
        migrated
            .get("keepalive_max_idle_hours")
            .and_then(Value::as_i64),
        Some(12),
        "旧配置必须补齐 12 小时闲置阈值：{migrated}"
    );
    assert_eq!(
        std::fs::read(&config_path).unwrap(),
        before,
        "读路径绝不允许写盘（否则打开设置页就是一次配置写入）"
    );

    std::fs::write(
        &config_path,
        r#"{"enabled": true, "keepalive_days": 0, "keepalive_policy_version": 1}"#,
    )
    .unwrap();
    let version_one = load_checkin_config_at(&config_path, &logs_path);
    assert_eq!(version_one["keepalive_days"], json!(7));
    assert_eq!(version_one["keepalive_max_idle_hours"], json!(12));
    assert_eq!(version_one[KEEPALIVE_POLICY_VERSION_FIELD], json!(3));

    // 已有版本号的 0 是用户的显式选择（关闭后台保活），不得改写。
    std::fs::write(
        &config_path,
        r#"{"enabled": true, "keepalive_days": 0, "keepalive_max_idle_hours": 96, "keepalive_policy_version": 2}"#,
    )
    .unwrap();
    let explicit_off = load_checkin_config_at(&config_path, &logs_path);
    assert_eq!(
        explicit_off.get("keepalive_days").and_then(Value::as_i64),
        Some(0),
        "显式关闭必须保持 0：{explicit_off}"
    );
    assert_eq!(
        explicit_off
            .get("keepalive_max_idle_hours")
            .and_then(Value::as_i64),
        Some(12),
        "版本 2 配置补入闲置阈值时仍要保留显式关闭：{explicit_off}"
    );

    std::fs::write(
        &config_path,
        r#"{"enabled": true, "keepalive_days": 0, "keepalive_max_idle_hours": 24, "keepalive_policy_version": 3}"#,
    )
    .unwrap();
    let version_three = load_checkin_config_at(&config_path, &logs_path);
    assert_eq!(version_three["keepalive_days"], json!(0));
    assert_eq!(version_three["keepalive_max_idle_hours"], json!(24));
    assert_eq!(version_three[KEEPALIVE_POLICY_VERSION_FIELD], json!(3));

    // 存量非 0 值不受迁移影响（只补版本号）。
    std::fs::write(&config_path, r#"{"enabled": true, "keepalive_days": 3}"#).unwrap();
    let kept = load_checkin_config_at(&config_path, &logs_path);
    assert_eq!(kept.get("keepalive_days").and_then(Value::as_i64), Some(3));
    assert_eq!(
        kept.get("keepalive_max_idle_hours").and_then(Value::as_i64),
        Some(12)
    );
    assert_eq!(
        kept.get(KEEPALIVE_POLICY_VERSION_FIELD)
            .and_then(Value::as_i64),
        Some(KEEPALIVE_POLICY_VERSION)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 保存路径必须把版本号写进文件：这是旧配置真正升级到新语义的唯一时机。
#[test]
fn save_keeps_explicit_zero_and_stamps_policy_version() {
    // 用户在设置页显式填 0 = 关闭后台保活：合并结果必须保留 0，并盖上版本号。
    let merged = merge_checkin_config(&json!({"enabled": true, "keepalive_days": 0}));
    assert_eq!(
        merged.get("keepalive_days").and_then(Value::as_i64),
        Some(0)
    );
    assert_eq!(
        merged
            .get(KEEPALIVE_POLICY_VERSION_FIELD)
            .and_then(Value::as_i64),
        Some(KEEPALIVE_POLICY_VERSION)
    );

    // 入参里的版本号一律不采信（不能靠回传旧配置把「已迁移」标记抹掉）。
    let forged = merge_checkin_config(&json!({
        "enabled": true,
        "keepalive_days": 0,
        "keepalive_policy_version": 1,
    }));
    assert_eq!(
        forged
            .get(KEEPALIVE_POLICY_VERSION_FIELD)
            .and_then(Value::as_i64),
        Some(KEEPALIVE_POLICY_VERSION),
        "版本号只由本工具写：{forged}"
    );
    assert_eq!(
        forged.get("keepalive_days").and_then(Value::as_i64),
        Some(0)
    );

    // 分片天数是可贯通的内部配置：显式值原样保留、缺失回落 7、越界值原样落盘由使用处收敛。
    assert_eq!(
        merge_checkin_config(&json!({"keepalive_shard_days": 3}))
            .get("keepalive_shard_days")
            .and_then(Value::as_i64),
        Some(3)
    );
    assert_eq!(
        default_checkin_config()
            .get("keepalive_shard_days")
            .and_then(Value::as_i64),
        Some(KEEPALIVE_SHARD_DAYS_DEFAULT)
    );
    // 出厂默认的保活阈值是 7 天（不再是 0 = 全量）。
    assert_eq!(
        default_checkin_config()
            .get("keepalive_days")
            .and_then(Value::as_i64),
        Some(KEEPALIVE_DEFAULT_DAYS)
    );
}

#[test]
fn parse_clock_accepts_short_forms_and_rejects_malformed_values() {
    assert_eq!(parse_clock("22:00"), Some((22, 0)));
    assert_eq!(parse_clock("9:5"), Some((9, 5)));
    assert_eq!(parse_clock("00:00"), Some((0, 0)));
    assert_eq!(parse_clock("23:59"), Some((23, 59)));

    for raw in [
        "24:00",     // 小时越界
        "23:60",     // 分钟越界
        "22",        // 缺分钟
        "",          // 空串
        "abc",       // 非数字
        "22:00:00",  // 多余字符
        "22:",       // 分钟为空
        ":00",       // 小时为空
        "-1:00",     // 符号
        "+1:00",     // 符号
        " 22:00",    // 前导空格
        "22:00 ",    // 尾随空格
        "０１:００", // 全角数字
    ] {
        assert_eq!(parse_clock(raw), None, "必须拒绝 {raw:?}");
    }
}

#[test]
fn checkin_window_defaults_to_unset_and_normalizes_on_save() {
    let defaults = default_checkin_config();
    assert_eq!(defaults.get("checkin_start"), Some(&json!("")));
    assert_eq!(defaults.get("checkin_end"), Some(&json!("")));

    // 合法值零填充后落盘。
    let merged = merge_checkin_config(&json!({
        "checkin_start": "9:5",
        "checkin_end": "23:30"
    }));
    assert_eq!(merged.get("checkin_start"), Some(&json!("09:05")));
    assert_eq!(merged.get("checkin_end"), Some(&json!("23:30")));
}

#[test]
fn checkin_window_invalid_values_normalize_to_empty_and_keep_other_fields() {
    // 缺失 → 空串。
    let missing = merge_checkin_config(&json!({}));
    assert_eq!(missing.get("checkin_start"), Some(&json!("")));
    assert_eq!(missing.get("checkin_end"), Some(&json!("")));

    // 非字符串 / 越界 / 格式错误 → 空串，不落盘未知值。
    for bad in [json!(1234), json!(null), json!(true), json!("25:00")] {
        let merged = merge_checkin_config(&json!({"checkin_start": bad}));
        assert_eq!(
            merged.get("checkin_start"),
            Some(&json!("")),
            "非法取值必须归一为空串: {bad:?}"
        );
    }

    // 其它字段与旧时间窗口字段不受影响。
    let merged = merge_checkin_config(&json!({
        "checkin_start": "25:00",
        "checkin_end": 1234,
        "enabled": false,
        "keepalive_days": 7,
        "start_hour": 3,
        "end_hour": 9
    }));
    assert_eq!(merged.get("enabled").and_then(Value::as_bool), Some(false));
    assert_eq!(
        merged.get("keepalive_days").and_then(Value::as_i64),
        Some(7)
    );
    assert_eq!(merged.get("start_hour").and_then(Value::as_i64), Some(3));
    assert_eq!(merged.get("end_hour").and_then(Value::as_i64), Some(9));
    assert_eq!(
        merged.get("lazy_refresh_hours").and_then(Value::as_i64),
        Some(24)
    );
}

#[test]
fn checkin_log_normalization_keeps_latest_already_per_identity_and_local_date() {
    let day = local_timestamp_ms(2026, 8, 20, 12);
    let logs = vec![
        json!({"accountId": "a", "email": "same", "result": "already", "ts": day + 1, "marker": "a-old"}),
        json!({"accountId": "b", "email": "same", "result": "already", "ts": day + 2, "marker": "b"}),
        json!({"accountId": "a", "email": "same", "result": "already", "ts": day + 3, "marker": "a-new"}),
        json!({"email": "legacy@example.com", "result": "already", "ts": day + 4, "marker": "legacy-old"}),
        json!({"email": "legacy@example.com", "result": "already", "ts": day + 5, "marker": "legacy-new"}),
        json!({"result": "already", "ts": day + 6, "marker": "no-identity"}),
    ];

    let normalized = normalize_checkin_logs(&logs, day + 10);
    let markers: Vec<&str> = normalized
        .iter()
        .filter_map(|entry| entry.get("marker").and_then(Value::as_str))
        .collect();

    assert_eq!(markers, vec!["b", "a-new", "legacy-new", "no-identity"]);
}

#[test]
fn checkin_log_identity_namespaces_stable_ids_and_legacy_email_fallbacks() {
    let day = local_timestamp_ms(2026, 8, 20, 12);
    let logs = vec![
        json!({"accountId": "same@example.com", "email": "display", "result": "already", "ts": day + 1, "marker": "stable-old"}),
        json!({"email": "same@example.com", "result": "already", "ts": day + 2, "marker": "legacy-old"}),
        json!({"accountId": "same@example.com", "email": "display", "result": "already", "ts": day + 3, "marker": "stable-new"}),
        json!({"email": "same@example.com", "result": "already", "ts": day + 4, "marker": "legacy-new"}),
    ];

    let normalized = normalize_checkin_logs(&logs, day + 10);
    let markers: Vec<&str> = normalized
        .iter()
        .filter_map(|entry| entry.get("marker").and_then(Value::as_str))
        .collect();

    assert_eq!(markers, vec!["stable-new", "legacy-new"]);
}

#[test]
fn checkin_log_normalization_keeps_already_for_separate_dates() {
    let first_day = local_timestamp_ms(2026, 8, 19, 12);
    let second_day = local_timestamp_ms(2026, 8, 20, 12);
    let logs = vec![
        json!({"accountId": "a", "result": "already", "ts": first_day}),
        json!({"accountId": "a", "result": "already", "ts": second_day}),
    ];

    assert_eq!(normalize_checkin_logs(&logs, second_day).len(), 2);
}

#[test]
fn checkin_log_normalization_preserves_success_and_error_multiplicity() {
    let day = local_timestamp_ms(2026, 8, 20, 12);
    let logs = vec![
        json!({"accountId": "a", "result": "success", "ts": day + 1}),
        json!({"accountId": "a", "result": "success", "ts": day + 2}),
        json!({"accountId": "a", "result": "error", "ts": day + 3}),
        json!({"accountId": "a", "result": "error", "ts": day + 4}),
    ];

    assert_eq!(normalize_checkin_logs(&logs, day + 10), logs);
}

#[test]
fn checkin_log_normalization_applies_retention_and_record_cap() {
    let now = local_timestamp_ms(2026, 8, 20, 12);
    let cutoff = now - CHECKIN_LOG_KEEP_DAYS * 24 * 3600 * 1000;
    let mut logs = vec![json!({
        "accountId": "old",
        "result": "success",
        "ts": cutoff - 1,
        "marker": -1,
    })];
    logs.extend((0..505).map(|marker| {
        json!({
            "accountId": "a",
            "result": "success",
            "ts": now,
            "marker": marker,
        })
    }));

    let normalized = normalize_checkin_logs(&logs, now);
    assert_eq!(normalized.len(), CHECKIN_LOG_MAX_RECORDS);
    assert_eq!(normalized[0]["marker"], 5);
    assert_eq!(normalized.last().unwrap()["marker"], 504);
}

#[test]
fn checkin_log_normalization_deduplicates_before_taking_final_500() {
    let now = local_timestamp_ms(2026, 8, 20, 12);
    let mut logs = vec![
        json!({"accountId": "duplicate", "result": "already", "ts": now - 2, "marker": "duplicate-old"}),
        json!({"accountId": "duplicate", "result": "already", "ts": now - 1, "marker": "duplicate-new"}),
    ];
    logs.extend((0..500).map(|marker| {
        json!({
            "accountId": "a",
            "result": "success",
            "ts": now,
            "marker": marker,
        })
    }));

    let normalized = normalize_checkin_logs(&logs, now);
    assert_eq!(normalized.len(), CHECKIN_LOG_MAX_RECORDS);
    assert_eq!(normalized[0]["marker"], 0);
    assert_eq!(normalized.last().unwrap()["marker"], 499);
    assert!(normalized
        .iter()
        .all(|entry| entry["marker"] != "duplicate-old"));
}

#[test]
fn checkin_log_normalization_is_idempotent() {
    let day = local_timestamp_ms(2026, 8, 20, 12);
    let logs = vec![
        json!({"accountId": "a", "result": "already", "ts": day + 1}),
        json!({"accountId": "a", "result": "already", "ts": day + 2}),
        json!({"accountId": "a", "result": "success", "ts": day + 3}),
    ];

    let once = normalize_checkin_logs(&logs, day + 10);
    assert_eq!(normalize_checkin_logs(&once, day + 10), once);
}

#[test]
fn persisted_checkin_log_compaction_writes_only_when_changed() {
    let day = local_timestamp_ms(2026, 8, 20, 12);
    let dir = std::env::temp_dir().join(format!(
        "workbuddy-shift-checkin-log-compaction-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("logs.json");
    let logs = json!([
        {"accountId": "a", "result": "already", "ts": day + 1},
        {"accountId": "a", "result": "already", "ts": day + 2}
    ]);
    std::fs::write(&path, serde_json::to_string_pretty(&logs).unwrap()).unwrap();

    assert!(compact_checkin_logs_at(&path, day + 10).unwrap());
    let after_first = std::fs::read_to_string(&path).unwrap();
    assert!(!compact_checkin_logs_at(&path, day + 10).unwrap());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), after_first);

    let missing = dir.join("missing.json");
    assert!(!compact_checkin_logs_at(&missing, day + 10).unwrap());
    assert!(!missing.exists());

    let corrupt = dir.join("corrupt.json");
    std::fs::write(&corrupt, "not-json").unwrap();
    assert!(!compact_checkin_logs_at(&corrupt, day + 10).unwrap());
    assert_eq!(std::fs::read_to_string(&corrupt).unwrap(), "not-json");

    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn parse_workbuddy_exe_cache_json_reads_exe() {
    let path = parse_workbuddy_exe_cache_json(
        r#"{ "exe": "D:\\Users\\Zhou\\AppData\\Local\\Programs\\WorkBuddy\\WorkBuddy.exe" }"#,
    )
    .expect("valid cache");
    assert_eq!(
        path.to_string_lossy(),
        r"D:\Users\Zhou\AppData\Local\Programs\WorkBuddy\WorkBuddy.exe"
    );
}

#[test]
fn parse_workbuddy_exe_cache_json_ignores_corrupt_and_empty() {
    assert!(parse_workbuddy_exe_cache_json("not-json").is_none());
    assert!(parse_workbuddy_exe_cache_json(r#"{ "exe": "  " }"#).is_none());
    assert!(parse_workbuddy_exe_cache_json("{}").is_none());
}

#[test]
fn workbuddy_exe_cache_reads_new_format_per_variant() {
    let text = r#"{
  "cn": "C:\\Programs\\WorkBuddy\\WorkBuddy.exe",
  "ai": "C:\\Programs\\WorkBuddyAI\\WorkBuddyAI.exe"
}"#;
    assert_eq!(
        parse_workbuddy_exe_cache_json_for(text, WbVariant::Cn)
            .unwrap()
            .to_string_lossy(),
        r"C:\Programs\WorkBuddy\WorkBuddy.exe"
    );
    assert_eq!(
        parse_workbuddy_exe_cache_json_for(text, WbVariant::Ai)
            .unwrap()
            .to_string_lossy(),
        r"C:\Programs\WorkBuddyAI\WorkBuddyAI.exe"
    );
}

#[test]
fn workbuddy_exe_cache_reads_legacy_single_key_as_cn_only() {
    let text = r#"{ "exe": "C:\\Programs\\WorkBuddy\\WorkBuddy.exe" }"#;
    assert!(parse_workbuddy_exe_cache_json_for(text, WbVariant::Cn).is_some());
    assert!(parse_workbuddy_exe_cache_json_for(text, WbVariant::Ai).is_none());
    assert!(parse_workbuddy_exe_cache_json_for(r#"{ "exe": "  " }"#, WbVariant::Cn).is_none());
    assert!(parse_workbuddy_exe_cache_json_for("not-json", WbVariant::Cn).is_none());
}

#[test]
fn workbuddy_exe_cache_write_upgrades_legacy_and_keeps_both_keys() {
    // 旧格式写入国际版 → 升级为新格式，且国内版旧值迁到 cn 键
    let migrated = upsert_workbuddy_exe_cache_json(
        r#"{ "exe": "/Applications/WorkBuddy.app" }"#,
        WbVariant::Ai,
        Path::new("/Applications/WorkBuddy AI.app"),
    );
    assert_eq!(
        parse_workbuddy_exe_cache_json_for(&migrated, WbVariant::Cn)
            .unwrap()
            .to_string_lossy(),
        "/Applications/WorkBuddy.app"
    );
    assert_eq!(
        parse_workbuddy_exe_cache_json_for(&migrated, WbVariant::Ai)
            .unwrap()
            .to_string_lossy(),
        "/Applications/WorkBuddy AI.app"
    );
    assert!(!migrated.contains("\"exe\""), "写回新格式: {migrated}");

    // 再写国内版：两档位互不覆盖
    let both = upsert_workbuddy_exe_cache_json(
        &migrated,
        WbVariant::Cn,
        Path::new("/Applications/CodeBuddy.app"),
    );
    assert_eq!(
        parse_workbuddy_exe_cache_json_for(&both, WbVariant::Cn)
            .unwrap()
            .to_string_lossy(),
        "/Applications/CodeBuddy.app"
    );
    assert_eq!(
        parse_workbuddy_exe_cache_json_for(&both, WbVariant::Ai)
            .unwrap()
            .to_string_lossy(),
        "/Applications/WorkBuddy AI.app"
    );

    // 损坏内容不从零继承，直接重建
    let recovered = upsert_workbuddy_exe_cache_json("not-json", WbVariant::Ai, Path::new("/x/a"));
    assert_eq!(
        parse_workbuddy_exe_cache_json_for(&recovered, WbVariant::Ai)
            .unwrap()
            .to_string_lossy(),
        "/x/a"
    );
}

#[test]
fn parse_codebuddy_cn_app_cache_json_reads_exe() {
    let path = parse_codebuddy_cn_app_cache_json(r#"{ "exe": "/Applications/CodeBuddy CN.app" }"#)
        .expect("valid cache");
    assert_eq!(path.to_string_lossy(), "/Applications/CodeBuddy CN.app");
}

#[test]
fn parse_codebuddy_cn_app_cache_json_ignores_corrupt_and_empty() {
    assert!(parse_codebuddy_cn_app_cache_json("not-json").is_none());
    assert!(parse_codebuddy_cn_app_cache_json(r#"{ "exe": "  " }"#).is_none());
    assert!(parse_codebuddy_cn_app_cache_json("{}").is_none());
}

#[test]
fn codebuddy_cn_app_cache_file_is_not_workbuddy_exe_cache() {
    assert_ne!(codebuddy_cn_app_cache_file(), workbuddy_exe_cache_file());
    assert!(codebuddy_cn_app_cache_file()
        .file_name()
        .is_some_and(|n| n == "codebuddy_cn_app.json"));
    assert_ne!(
        codebuddy_ide_app_cache_file(),
        codebuddy_cn_app_cache_file()
    );
    assert!(codebuddy_ide_app_cache_file()
        .file_name()
        .is_some_and(|n| n == "codebuddy_ide_app.json"));
}

#[test]
fn default_http_user_agent_matches_official_chrome_desktop() {
    assert_eq!(
        DEFAULT_HTTP_USER_AGENT,
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/152.0.0.0 Safari/537.36"
    );
    let _ = http_client_builder();
}

#[test]
fn route_missing_is_404_only() {
    assert!(is_route_missing(
        &json!({"code": 404, "message": "not found"})
    ));
    assert!(is_route_missing(&json!({"code": "404"})));
    assert!(is_route_missing(&json!({"data": {"code": 404}})));
    // 非 404 一律不得当作路径问题回落。
    assert!(!is_route_missing(
        &json!({"code": 401, "message": "unauthorized"})
    ));
    assert!(!is_route_missing(&json!({"code": 403})));
    assert!(!is_route_missing(
        &json!({"code": 10085, "msg": "请求不合法"})
    ));
    assert!(!is_route_missing(
        &json!({"code": -1, "message": "error sending request"})
    ));
    assert!(!is_route_missing(&json!({"code": 0, "data": {}})));
    assert!(!is_route_missing(&Value::Null));
}

/// 限额监听配置：默认开启、显式 false 生效、损坏/缺字段回默认，且只写已知字段。
#[test]
fn rate_limit_config_defaults_to_enabled_and_keeps_only_known_fields() {
    let dir = std::env::temp_dir().join(format!(
        "workbuddy-shift-rate-limit-config-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("rate_limit_config.json");

    // 文件缺失 → 默认开启、未卸载过、IDE 日志扫描开启。
    let defaults = load_rate_limit_config_at(&path);
    assert_eq!(defaults.get("enabled").and_then(Value::as_bool), Some(true));
    assert_eq!(
        defaults.get("hookOptOut").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        defaults.get("scanIdeLogs").and_then(Value::as_bool),
        Some(true)
    );

    // 显式关闭 → 生效。
    save_rate_limit_config_at(
        &path,
        &json!({"enabled": false, "scanIdeLogs": false, "extra": 1}),
    )
    .unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved.get("enabled").and_then(Value::as_bool), Some(false));
    assert_eq!(
        saved.get("scanIdeLogs").and_then(Value::as_bool),
        Some(false),
        "scanIdeLogs 显式 false 必须落盘"
    );
    assert!(saved.get("extra").is_none(), "只保留已知字段: {saved}");
    assert_eq!(
        saved.as_object().unwrap().len(),
        4,
        "只有 enabled + hookOptOut + scanIdeLogs + crossClientInfer"
    );
    assert_eq!(
        load_rate_limit_config_at(&path)
            .get("scanIdeLogs")
            .and_then(Value::as_bool),
        Some(false),
        "读回仍是显式 false（不被默认值冲掉）"
    );

    // 显式 true 与显式 false 都如实往返（默认值不覆盖显式值）。
    save_rate_limit_config_at(&path, &json!({"scanIdeLogs": true})).unwrap();
    let round_trip = load_rate_limit_config_at(&path);
    assert_eq!(
        round_trip.get("scanIdeLogs").and_then(Value::as_bool),
        Some(true)
    );

    // 损坏内容 / 类型不符 → 回默认，不报错。
    std::fs::write(&path, "not-json").unwrap();
    assert_eq!(
        load_rate_limit_config_at(&path)
            .get("enabled")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        load_rate_limit_config_at(&path)
            .get("scanIdeLogs")
            .and_then(Value::as_bool),
        Some(true)
    );
    std::fs::write(&path, json!({"enabled": "no"}).to_string()).unwrap();
    assert_eq!(
        load_rate_limit_config_at(&path)
            .get("enabled")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert!(rate_limit_config_file().ends_with("rate_limit_config.json"));
    std::fs::remove_dir_all(&dir).ok();
}

/// `hookOptOut` 与 `enabled` 并列：只保留已知字段，且单字段改写不动另一个开关。
#[test]
fn rate_limit_hook_opt_out_survives_known_field_merge() {
    let dir = std::env::temp_dir().join(format!(
        "workbuddy-shift-rate-limit-opt-out-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("rate_limit_config.json");

    // 只保留已知字段：多余键不落盘。
    save_rate_limit_config_at(
        &path,
        &json!({"enabled": false, "hookOptOut": true, "scanIdeLogs": false, "unknown": "x"}),
    )
    .unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved.get("hookOptOut").and_then(Value::as_bool), Some(true));
    assert_eq!(saved.get("enabled").and_then(Value::as_bool), Some(false));
    assert!(saved.get("unknown").is_none(), "只保留已知字段: {saved}");

    // 单字段改写：置 true / 置 false 都不动 `enabled` 与 `scanIdeLogs`。
    let after_opt_out = set_rate_limit_hook_opt_out_at(&path, true).unwrap();
    assert_eq!(
        after_opt_out.get("hookOptOut").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        after_opt_out.get("enabled").and_then(Value::as_bool),
        Some(false),
        "改写 hookOptOut 不得重置限额监听开关"
    );
    assert_eq!(
        after_opt_out.get("scanIdeLogs").and_then(Value::as_bool),
        Some(false),
        "改写 hookOptOut 不得重置 IDE 日志扫描开关"
    );
    let cleared = set_rate_limit_hook_opt_out_at(&path, false).unwrap();
    assert_eq!(
        cleared.get("hookOptOut").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(cleared.get("enabled").and_then(Value::as_bool), Some(false));
    assert_eq!(
        cleared.get("scanIdeLogs").and_then(Value::as_bool),
        Some(false)
    );
    // 配置缺失时也能写入（首次卸载 / 首次接入）。
    let fresh = dir.join("fresh.json");
    assert_eq!(
        set_rate_limit_hook_opt_out_at(&fresh, true)
            .unwrap()
            .get("hookOptOut")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        load_rate_limit_config_at(&fresh)
            .get("enabled")
            .and_then(Value::as_bool),
        Some(true)
    );

    std::fs::remove_dir_all(&dir).ok();
}

/// 轮换推迟提示预算：同日第 1..5 次放行、第 6 次拒绝；跨日重置；损坏回退 0。
#[test]
fn rotate_notify_budget_caps_per_local_day_and_resets_on_a_new_day() {
    let dir = std::env::temp_dir().join(format!(
        "workbuddy-shift-rotate-notify-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(ROTATE_NOTIFY_FILE_NAME);
    let today = "2026-09-18";

    // 文件不存在 → 从 0 开始，前 5 次都放行。
    for expected_count in 1..=ROTATE_NOTIFY_DAILY_LIMIT {
        assert!(
            try_consume_rotate_notify_at(&path, today),
            "第 {expected_count} 次应放行"
        );
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["count"], json!(expected_count));
        assert_eq!(saved["date"], json!(today));
    }
    // 第 6 次：拒绝，且预算文件不再被改写（仍停在 5）。
    assert!(!try_consume_rotate_notify_at(&path, today));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["count"], json!(ROTATE_NOTIFY_DAILY_LIMIT));

    // 跨日：日期变化即清零，重新放行。
    assert!(try_consume_rotate_notify_at(&path, "2026-09-19"));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["date"], json!("2026-09-19"));
    assert_eq!(saved["count"], json!(1));

    // 损坏 / 字段缺失 / 类型不符 → 按 0 计（不阻塞轮换）。
    for broken in [
        "not-json",
        "{}",
        r#"{"date":"2026-09-20","count":"many"}"#,
        "[]",
    ] {
        std::fs::write(&path, broken).unwrap();
        assert!(
            try_consume_rotate_notify_at(&path, today),
            "损坏内容应按 0 计: {broken}"
        );
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["count"], json!(1), "损坏后从 1 重新起算: {broken}");
        assert_eq!(saved["date"], json!(today));
    }

    // 空日期视为不可用（不写坏文件）。
    std::fs::remove_file(&path).unwrap();
    assert!(!try_consume_rotate_notify_at(&path, ""));
    assert!(!path.exists());
    assert!(auto_rotate_notify_file().ends_with(ROTATE_NOTIFY_FILE_NAME));
    std::fs::remove_dir_all(&dir).ok();
}

// -----------------------------------------------------------------------
// 沙箱判定（WB_SHIFT_HOME 重定向 → 界面角标）
// -----------------------------------------------------------------------

/// 「真实家目录」取一个**确实存在**的目录：`canonicalize` 生效才能验证
/// 大小写 / 尾斜杠归一，也不依赖跑测试的机器上家目录长什么样。
fn sandbox_real_home() -> PathBuf {
    std::env::temp_dir()
}

fn sandbox_as_str(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

#[test]
fn sandbox_flag_is_false_without_env() {
    assert!(!is_sandboxed_home(None, &sandbox_real_home()));
}

#[test]
fn sandbox_flag_is_false_for_blank_env() {
    assert!(!is_sandboxed_home(Some(""), &sandbox_real_home()));
    assert!(!is_sandboxed_home(Some("   "), &sandbox_real_home()));
}

#[test]
fn sandbox_flag_is_false_when_env_equals_real_home() {
    let home = sandbox_real_home();
    assert!(!is_sandboxed_home(Some(&sandbox_as_str(&home)), &home));
}

/// 尾分隔符差异仍是同一个目录：`D:\wb-shift-dev\` == `D:\wb-shift-dev`。
#[test]
fn sandbox_flag_is_false_with_trailing_separator() {
    let home = sandbox_real_home();
    let with_sep = format!("{}{}", sandbox_as_str(&home), std::path::MAIN_SEPARATOR);
    assert!(!is_sandboxed_home(Some(&with_sep), &home));
}

/// 大小写差异只在大小写不敏感的机器上有意义（Windows / 默认 macOS 卷）。
#[cfg(windows)]
#[test]
fn sandbox_flag_ignores_case_difference() {
    let home = sandbox_real_home();
    let upper = sandbox_as_str(&home).to_uppercase();
    assert!(!is_sandboxed_home(Some(&upper), &home));
}

/// 家目录下的子目录同样算「重定向」：沙箱常常就落在家目录里。
#[test]
fn sandbox_flag_is_true_for_real_home_subdirectory() {
    let home = sandbox_real_home();
    let sandbox = home.join("wb-shift-dev-sandbox-probe");
    assert!(is_sandboxed_home(Some(&sandbox_as_str(&sandbox)), &home));
}

#[test]
fn sandbox_flag_is_true_for_unrelated_path() {
    let home = sandbox_real_home();
    assert!(is_sandboxed_home(Some(r"D:\wb-shift-dev"), &home));
}

// -----------------------------------------------------------------------
// 开发构建默认沙箱家目录（`tauri dev` 兜底，见 dev_home_dir_at）
// -----------------------------------------------------------------------

/// 没有 `WB_DEV_SANDBOX` → 真实家目录下的隐藏目录。
#[test]
fn dev_home_dir_at_defaults_to_hidden_dir_under_real_home() {
    let home = sandbox_real_home();
    assert_eq!(
        dev_home_dir_at(None, &home),
        home.join(DEV_SANDBOX_DIR_NAME)
    );
}

/// 空串环境变量等同于没设：不能把沙箱解析成空路径 / 当前工作目录。
#[test]
fn dev_home_dir_at_treats_empty_candidate_as_unset() {
    let home = sandbox_real_home();
    assert_eq!(
        dev_home_dir_at(Some(""), &home),
        home.join(DEV_SANDBOX_DIR_NAME)
    );
}

/// 全空白同理（`set WB_DEV_SANDBOX=   ` 这种手滑写法）。
#[test]
fn dev_home_dir_at_treats_blank_candidate_as_unset() {
    let home = sandbox_real_home();
    assert_eq!(
        dev_home_dir_at(Some("  "), &home),
        home.join(DEV_SANDBOX_DIR_NAME)
    );
    assert_eq!(
        dev_home_dir_at(Some("\t\n "), &home),
        home.join(DEV_SANDBOX_DIR_NAME)
    );
}

/// 绝对路径原样生效（启动器的 D 盘沙箱必须不被改写）。
///
/// 盘符路径只有 Windows 认作绝对路径，其它平台用各自的前缀验证同一规则。
#[test]
fn dev_home_dir_at_keeps_absolute_candidate() {
    let home = sandbox_real_home();
    #[cfg(windows)]
    {
        // 正斜杠与反斜杠两种写法都要落在同一个盘符目录上。
        for raw in [r"D:\wb-shift-dev", "D:/wb-shift-dev"] {
            let resolved = dev_home_dir_at(Some(raw), &home);
            assert!(resolved.is_absolute(), "必须是绝对路径: {raw}");
            assert_eq!(
                resolved,
                Path::new("D:/wb-shift-dev"),
                "绝对路径不得再挂到家目录下: {raw}"
            );
        }
    }
    #[cfg(not(windows))]
    {
        let resolved = dev_home_dir_at(Some("/d/wb-shift-dev"), &home);
        assert!(resolved.is_absolute());
        assert_eq!(resolved, Path::new("/d/wb-shift-dev"));
    }
}

/// 相对路径基于真实家目录解析，结果一定是绝对路径（工作目录不可信）。
#[test]
fn dev_home_dir_at_resolves_relative_candidate_against_real_home() {
    let home = sandbox_real_home();
    let resolved = dev_home_dir_at(Some("relative/dir"), &home);
    assert_eq!(resolved, home.join("relative/dir"));
    assert!(resolved.is_absolute());
    assert!(resolved.starts_with(&home));
}

// ---------------------------------------------------------------------------
// issue #189：传输层失败分类（`config/failure.rs`）
// ---------------------------------------------------------------------------

/// 用户可见文案的硬约束：不含 `<html` / `<!DOCTYPE` / 任何标签。
fn assert_no_markup(text: &str) {
    let lower = text.to_ascii_lowercase();
    assert!(!lower.contains("<html"), "用户可见文案不得含 <html：{text}");
    assert!(
        !lower.contains("<!doctype"),
        "用户可见文案不得含 <!DOCTYPE：{text}"
    );
    assert!(!text.contains('<'), "用户可见文案不得含标签：{text}");
    assert!(!text.contains('>'), "用户可见文案不得含标签：{text}");
}

const LOGIN_PAGE: &str = "<!DOCTYPE html><html><head><title>登录 - WorkBuddy</title>\
    </head><body><form id=\"login\"><input name=\"account\">扫码登录</form></body></html>";

const GATEWAY_PAGE: &str = "<html><head><title>502 Bad Gateway</title></head>\
    <body><center><h1>502 Bad Gateway</h1></center><hr><center>openresty</center></body></html>";

/// 登录页 HTML → LoginExpired，文案告诉用户「去重新登录」。
#[test]
fn login_page_html_is_login_expired() {
    assert_eq!(classify_body(LOGIN_PAGE), FailureKind::LoginExpired);

    let response = failure_response(401, LOGIN_PAGE);
    let message = response["message"].as_str().unwrap_or_default();
    assert_eq!(message, "登录已失效，需要重新登录");
    assert_no_markup(message);
    assert_eq!(response[FAILURE_KIND_FIELD], "login_expired");
    assert_eq!(response[HTTP_STATUS_FIELD], 401);
    // 401 是既有判据依赖的取值，不能被分类器改掉。
    assert_eq!(response["code"], 401);
}

/// 网关 / 代理错误页 → GatewayHtml：文案指向「代理或网关」，不是「去重登」。
#[test]
fn gateway_html_is_not_reported_as_login_expired() {
    assert_eq!(classify_body(GATEWAY_PAGE), FailureKind::GatewayHtml);

    let response = failure_response(502, GATEWAY_PAGE);
    let message = response["message"].as_str().unwrap_or_default();
    assert!(message.contains("代理或网关"), "{message}");
    assert_no_markup(message);
    assert_eq!(response[FAILURE_KIND_FIELD], "gateway_html");
    assert_eq!(response["code"], 502);
}

/// `401 Authorization Required` 是网关页，**不能**因为含 `authorization` 就误报登录失效。
#[test]
fn nginx_authorization_required_stays_gateway_html() {
    let body = "<html><head><title>401 Authorization Required</title></head>\
        <body><h1>401 Authorization Required</h1></body></html>";
    assert_eq!(classify_body(body), FailureKind::GatewayHtml);
}

/// 空响应 / 纯文本 → Malformed：只说「格式异常 + 状态码」，不 echo 正文。
#[test]
fn empty_and_plain_text_bodies_are_malformed() {
    for body in ["", "   \n\t ", "upstream connect error or disconnect/reset"] {
        let kind = classify_body(body);
        assert_eq!(kind, FailureKind::Malformed, "正文：{body:?}");
        let message = kind.message(500);
        assert_eq!(message, "返回格式异常（HTTP 500）");
        assert_no_markup(&message);
    }
    // 状态码必须进文案：没有正文时它是唯一可诊断的信息。
    assert_eq!(classify_body("").message(503), "返回格式异常（HTTP 503）");
}

/// 超大 HTML：分类不看长度，摘要被截断且不含标签，用户文案仍是固定短句。
#[test]
fn oversized_html_is_truncated_without_markup() {
    let mut body = String::from(
        "<!DOCTYPE html><html><head><title>503 服务暂时不可用</title>\
        </head><body>",
    );
    body.push_str(&"<div class=\"row\">维护中</div>".repeat(2_000));
    body.push_str("</body></html>");
    assert!(
        body.len() > 60_000,
        "构造的超大正文只有 {} 字节",
        body.len()
    );

    assert_eq!(classify_body(&body), FailureKind::GatewayHtml);

    let summary = diagnostic_summary(503, &body);
    assert!(
        summary.chars().count() <= DIAGNOSTIC_LIMIT + 16,
        "摘要应当是「HTTP xxx · 」+≤{DIAGNOSTIC_LIMIT} 字符：{}",
        summary.chars().count()
    );
    assert_no_markup(&summary);
    assert!(summary.contains("503"), "{summary}");

    let response = failure_response(503, &body);
    assert_no_markup(response["message"].as_str().unwrap_or_default());
    // 返回值里不得出现正文：整段 HTML 一个字都不许出现在任何字段里。
    let serialized = response.to_string();
    assert!(
        !serialized.to_ascii_lowercase().contains("<html"),
        "响应对象里不得带原始正文：{serialized}"
    );
    assert!(!serialized.contains("维护中"), "{serialized}");
}

/// JSON 里本来是人话：逐字保留，且不打 `failureKind`（不能把官方文案改掉）。
#[test]
fn plain_json_error_message_is_kept_verbatim() {
    let payload = json!({"code": 400, "message": "积分包已过期，请重新购买"});
    let sanitized = sanitize_error_payload(400, payload.clone(), None);
    assert_eq!(sanitized, payload, "人话必须逐字保留");
    assert!(sanitized.get(FAILURE_KIND_FIELD).is_none());
    assert!(!is_html_failure(&sanitized));
}

/// JSON 里夹带整页 HTML：换成分类文案 + 打上档位，业务码不动。
#[test]
fn json_error_carrying_html_is_sanitized() {
    let payload = json!({"code": 401, "message": LOGIN_PAGE, "data": {"trace": "x"}});
    let sanitized = sanitize_error_payload(401, payload, None);

    assert_eq!(sanitized["code"], 401, "业务码不得被改写");
    assert_eq!(sanitized["data"]["trace"], "x");
    assert_eq!(sanitized["message"], "登录已失效，需要重新登录");
    assert_eq!(sanitized[FAILURE_KIND_FIELD], "login_expired");
    assert_no_markup(sanitized.to_string().as_str());
    assert!(is_html_failure(&sanitized));
}

/// 嵌套在 `data` 里的网页正文同样要清掉。
#[test]
fn nested_data_message_is_sanitized() {
    let payload = json!({"code": 502, "data": {"msg": GATEWAY_PAGE}});
    let sanitized = sanitize_error_payload(502, payload, None);
    let nested = sanitized["data"]["msg"].as_str().unwrap_or_default();
    assert!(nested.contains("代理或网关"), "{nested}");
    assert_no_markup(nested);
}

/// 2xx 却是网页：绝不能报成成功（`code` 必须是 -1），否则签到会把网关页读成「状态正常」。
#[test]
fn html_with_success_status_is_not_success() {
    let response = failure_response(200, LOGIN_PAGE);
    assert_eq!(response["code"], -1, "200 的网页不得保留成功码");
    assert_eq!(response[HTTP_STATUS_FIELD], 200);
    assert!(is_html_failure(&response));
}

/// 档位字符串是机器契约：往返转换稳定，未知取值退化成 `None` 而不是 panic。
#[test]
fn failure_kind_wire_roundtrip() {
    for kind in [
        FailureKind::LoginExpired,
        FailureKind::GatewayHtml,
        FailureKind::Upstream,
        FailureKind::Malformed,
    ] {
        assert_eq!(FailureKind::from_wire(kind.as_wire()), Some(kind));
    }
    assert_eq!(FailureKind::from_wire("something-new"), None);
    assert_eq!(FailureKind::from_wire(""), None);
    // 只有 HTML 的两档算「网页」。
    assert!(FailureKind::LoginExpired.is_html());
    assert!(FailureKind::GatewayHtml.is_html());
    assert!(!FailureKind::Upstream.is_html());
    assert!(!FailureKind::Malformed.is_html());
}

/// 缺 `failureKind` 的老响应：`is_html_failure` 必须给 `false`（保守，不改判定）。
#[test]
fn is_html_failure_defaults_to_false() {
    assert!(!is_html_failure(
        &json!({"code": 401, "message": "Unauthorized"})
    ));
    assert!(!is_html_failure(&json!({"failureKind": "upstream"})));
    assert!(!is_html_failure(&Value::Null));
    assert!(is_html_failure(&json!({"failureKind": "gateway_html"})));
}

/// `limit a < b` 这种普通文本里的单个小于号不能被当成标签吞掉。
#[test]
fn strip_markup_keeps_plain_less_than() {
    assert_eq!(strip_markup("limit a < b"), "limit a < b");
    assert_eq!(strip_markup("<b>粗体</b> 正文"), "粗体 正文");
    assert_eq!(
        strip_markup("<html><body>  \n  多  空白 </body></html>"),
        "多 空白"
    );
}

/// 自建传输层（daily_activity）复用的入口与主分类器同源。
#[test]
fn user_message_for_body_matches_classifier() {
    assert_eq!(
        user_message_for_body(401, LOGIN_PAGE),
        "登录已失效，需要重新登录"
    );
    assert_eq!(
        user_message_for_body(502, GATEWAY_PAGE),
        "服务端返回了网页而不是数据，可能是代理或网关拦截"
    );
    assert_eq!(user_message_for_body(200, ""), "返回格式异常（HTTP 200）");
}

const APISIX_401_HTML: &str = "<html>\n<head><title>401 Authorization Required</title></head>\n\
    <body>\n<center><h1>401 Authorization Required</h1></center>\n\
    <hr><center>APISIX/3.9.1</center>\n</body>\n</html>\n";

const APISIX_BEARER_INVALID_TOKEN_AUTH: &str = r#"Bearer realm="copilot", error="invalid_token", error_description="Session has been revoked, please login again""#;

#[test]
fn failure_response_with_auth_upgrades_apisix_401_bearer_invalid_token_to_login_expired() {
    // classify_body 与裸 failure_response 保持 GatewayHtml，不因响应体含 Authorization 误判。
    assert_eq!(classify_body(APISIX_401_HTML), FailureKind::GatewayHtml);
    assert_eq!(
        failure_response(401, APISIX_401_HTML)[FAILURE_KIND_FIELD],
        "gateway_html"
    );

    for auth in [
        APISIX_BEARER_INVALID_TOKEN_AUTH,
        r#"bearer error="expired_token""#,
        r#"BEARER REALM="copilot", ERROR = "INVALID_TOKEN""#,
        r#"Bearer error = invalid_token"#,
        r#"Bearer error=expired_token, realm="copilot""#,
        r#"Basic realm="x", Bearer realm="copilot", error="invalid_token""#,
    ] {
        let resp = failure_response_with_auth(401, APISIX_401_HTML, Some(auth));
        assert_eq!(resp["code"], 401, "auth={auth}");
        assert_eq!(resp["message"], "登录已失效，需要重新登录", "auth={auth}");
        assert_eq!(resp[FAILURE_KIND_FIELD], "login_expired", "auth={auth}");
        assert_eq!(resp[HTTP_STATUS_FIELD], 401, "auth={auth}");
        assert_no_markup(resp["message"].as_str().unwrap_or_default());
    }
}

#[test]
fn failure_response_with_auth_keeps_gateway_html_when_not_bearer_invalid_token() {
    for auth in [
        None,
        Some(""),
        Some(r#"Basic realm="copilot""#),
        Some(r#"Basic realm="Bearer", error="invalid_token""#),
        Some(r#"Bearer realm="copilot""#),
        Some(r#"Bearer error="invalid_request""#),
        Some(r#"Bearer error="insufficient_scope""#),
        Some(r#"Bearer error_description="invalid_token""#),
        Some(r#"Bearer error="invalid_token_extra""#),
    ] {
        let resp = failure_response_with_auth(401, APISIX_401_HTML, auth);
        assert_eq!(resp["code"], 401, "auth={auth:?}");
        assert_eq!(resp[FAILURE_KIND_FIELD], "gateway_html", "auth={auth:?}");
        assert_eq!(resp[HTTP_STATUS_FIELD], 401, "auth={auth:?}");
    }

    // 非 401 的网关 HTML（403 / 502）即使带 Bearer 头也不升级；401 空正文/纯文本
    // 在**没有**该响应头时仍是 malformed（带响应头的升级用例见
    // `failure_response_with_auth_promotes_empty_401_with_bearer_invalid_token`）。
    for (status, body, auth, expected_kind) in [
        (
            403,
            APISIX_401_HTML,
            Some(APISIX_BEARER_INVALID_TOKEN_AUTH),
            "gateway_html",
        ),
        (
            502,
            GATEWAY_PAGE,
            Some(APISIX_BEARER_INVALID_TOKEN_AUTH),
            "gateway_html",
        ),
        (401, "", None, "malformed"),
        (401, "plain text", None, "malformed"),
    ] {
        let resp = failure_response_with_auth(status, body, auth);
        assert_eq!(resp["code"], status, "auth={auth:?}");
        assert_eq!(resp[FAILURE_KIND_FIELD], expected_kind, "auth={auth:?}");
        assert_eq!(resp[HTTP_STATUS_FIELD], status);
    }
}

async fn spawn_http_response_once(
    status_line: &str,
    extra_headers: &str,
    body: &str,
) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local test listener");
    let addr = listener.local_addr().expect("listener local_addr");
    let response = format!(
        "HTTP/1.1 {status_line}\r\n\
         {extra_headers}\
         Content-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         \r\n\
         {body}",
        body.len()
    );

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept client");
        let mut req_buf = Vec::new();
        let mut chunk = [0u8; 1024];
        while !req_buf.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = stream.read(&mut chunk).await.expect("read request");
            if n == 0 {
                break;
            }
            req_buf.extend_from_slice(&chunk[..n]);
            if req_buf.len() > 16 * 1024 {
                break;
            }
        }
        stream
            .write_all(response.as_bytes())
            .await
            .expect("write response");
        stream.flush().await.expect("flush response");
        let _ = stream.shutdown().await;
    });

    (addr, server)
}

#[tokio::test]
async fn http_request_classifies_apisix_401_bearer_invalid_token_as_login_expired() {
    let headers = format!("WWW-Authenticate: {APISIX_BEARER_INVALID_TOKEN_AUTH}\r\n");
    let (addr, server) =
        spawn_http_response_once("401 Authorization Required", &headers, APISIX_401_HTML).await;

    let url = format!("http://{addr}/v2/billing/meter");
    let (result, http_status) =
        super::http::http_request_with_status(&url, "GET", None, None).await;
    server.await.expect("server task finished");

    assert_eq!(http_status, Some(401));
    assert_eq!(result["code"], 401, "{result}");
    assert_eq!(result["message"], "登录已失效，需要重新登录", "{result}");
    assert_eq!(result[FAILURE_KIND_FIELD], "login_expired", "{result}");
    assert_eq!(result[HTTP_STATUS_FIELD], 401, "{result}");
}

#[tokio::test]
async fn http_request_keeps_bare_401_html_without_bearer_header_as_gateway_html() {
    let (addr, server) =
        spawn_http_response_once("401 Authorization Required", "", APISIX_401_HTML).await;

    let url = format!("http://{addr}/v2/billing/meter");
    let result = http_request(&url, "GET", None, None).await;
    server.await.expect("server task finished");

    assert_eq!(result["code"], 401, "{result}");
    assert_eq!(result[FAILURE_KIND_FIELD], "gateway_html", "{result}");
    assert_eq!(result[HTTP_STATUS_FIELD], 401, "{result}");
}

/// 401 + `Bearer invalid_token` + **空正文**：必须报「登录已失效」。
///
/// 旧判据要求正文先被判成 `GatewayHtml`，于是空正文这一档退化成
/// 「返回格式异常（HTTP 401）」——用户看不到「去重新登录」这一步（本轮修复的症状）。
/// 无该响应头时仍是 `Malformed`（原断言不变，见上一个用例）。
#[test]
fn failure_response_with_auth_promotes_empty_401_with_bearer_invalid_token() {
    for body in ["", "   \n\t ", "plain text", "upstream connect error"] {
        let resp = failure_response_with_auth(401, body, Some(APISIX_BEARER_INVALID_TOKEN_AUTH));
        assert_eq!(resp["code"], 401, "body={body:?}");
        assert_eq!(
            resp[FAILURE_KIND_FIELD], "login_expired",
            "401 + Bearer invalid_token 不论正文形态都算登录失效：body={body:?}"
        );
        assert_eq!(resp["message"], "登录已失效，需要重新登录", "body={body:?}");
        assert_no_markup(resp["message"].as_str().unwrap_or_default());
    }

    // 网关 HTML 依然升级（回归保护）。
    assert_eq!(
        failure_response_with_auth(401, APISIX_401_HTML, Some(APISIX_BEARER_INVALID_TOKEN_AUTH))
            [FAILURE_KIND_FIELD],
        "login_expired"
    );

    // 无响应头：空正文仍是 Malformed、网关页仍是 GatewayHtml（一条都不许变）。
    assert_eq!(
        failure_response_with_auth(401, "", None)[FAILURE_KIND_FIELD],
        "malformed"
    );
    assert_eq!(
        failure_response_with_auth(401, APISIX_401_HTML, None)[FAILURE_KIND_FIELD],
        "gateway_html"
    );

    // 非 Bearer 的鉴权挑战（Basic / 其它 error 值）不得升级。
    for auth in [
        Some(r#"Basic realm="copilot""#),
        Some(r#"Bearer error="invalid_request""#),
        Some(r#"Bearer realm="copilot""#),
    ] {
        assert_eq!(
            failure_response_with_auth(401, "", auth)[FAILURE_KIND_FIELD],
            "malformed",
            "auth={auth:?}"
        );
    }
}

/// 多段 `WWW-Authenticate`（`Basic …` 一行、`Bearer invalid_token` 另一行）必须都能读到。
///
/// RFC 9110 §11.6.1 允许把多段头字段当逗号分隔列表看；旧实现只取第一条，
/// 于是 `Basic realm="x"` 之后那条 `Bearer` 被丢掉，401 退化成「网关错误页」。
#[tokio::test]
async fn http_request_reads_all_www_authenticate_header_values() {
    let headers = "WWW-Authenticate: Basic realm=\"x\"\r\n\
                   WWW-Authenticate: Bearer realm=\"copilot\", error=\"invalid_token\"\r\n";
    let (addr, server) =
        spawn_http_response_once("401 Authorization Required", headers, APISIX_401_HTML).await;

    let url = format!("http://{addr}/v2/billing/meter");
    let result = http_request(&url, "GET", None, None).await;
    server.await.expect("server task finished");

    assert_eq!(result["code"], 401, "{result}");
    assert_eq!(result[FAILURE_KIND_FIELD], "login_expired", "{result}");
    assert_eq!(result["message"], "登录已失效，需要重新登录", "{result}");
}

/// 同一份多段头拼成字符串后，解析器仍按「引号内逗号不拆」的规则工作。
#[test]
fn multi_value_www_authenticate_parses_as_comma_list() {
    // `Basic` 在引号内带逗号，也不能把后面的 `Bearer` 段挤掉。
    let joined = r#"Basic realm="a,b", Bearer realm="copilot", error="invalid_token""#;
    assert_eq!(
        failure_response_with_auth(401, APISIX_401_HTML, Some(joined))[FAILURE_KIND_FIELD],
        "login_expired"
    );
    // 只有非 Bearer 的挑战：不得升级。
    let other = r#"Basic realm="x", Digest realm="y""#;
    assert_eq!(
        failure_response_with_auth(401, "", Some(other))[FAILURE_KIND_FIELD],
        "malformed"
    );
}

// ---------------------------------------------------------------------------
// issue #56：JSON 内嵌网关页也必须用同一套 401 + Bearer 判据
//
// 旧实现只在「正文不是 JSON」的分支把 `WWW-Authenticate` 传下去，于是
// `401 + Bearer error="invalid_token"` 且网页藏在 `message` / `data.message` 时，
// 档位停在 `gateway_html`，界面显示「网关拦截」而不是「登录已失效」。
// ---------------------------------------------------------------------------

/// 用例 1：401 + `Bearer invalid_token` + JSON `{"message": "<html>…</html>"}`。
#[test]
fn json_401_with_bearer_invalid_token_promotes_embedded_html_message() {
    let payload = json!({"code": 401, "message": APISIX_401_HTML, "data": {"trace": "t-1"}});
    let sanitized = sanitize_error_payload(401, payload, Some(APISIX_BEARER_INVALID_TOKEN_AUTH));

    // 只提升档位：业务码与其余结构一个字节都不许动（401 刷新重试依赖它们）。
    assert_eq!(sanitized["code"], 401, "业务码不得被改写：{sanitized}");
    assert_eq!(sanitized["data"]["trace"], "t-1", "{sanitized}");
    assert_eq!(
        sanitized[FAILURE_KIND_FIELD], "login_expired",
        "{sanitized}"
    );
    assert_eq!(
        sanitized["message"], "登录已失效，需要重新登录",
        "内嵌网页文案要换成重登提示：{sanitized}"
    );
    assert_no_markup(sanitized["message"].as_str().unwrap_or_default());
    assert_eq!(sanitized[HTTP_STATUS_FIELD], 401);
}

/// 用例 2：网页嵌在 `data.message` 里，判据与直接返回网页时一致。
#[test]
fn json_401_with_bearer_invalid_token_promotes_embedded_html_in_data_message() {
    let payload = json!({"code": 401, "data": {"message": APISIX_401_HTML}});
    let sanitized = sanitize_error_payload(401, payload, Some(APISIX_BEARER_INVALID_TOKEN_AUTH));

    assert_eq!(sanitized["code"], 401, "{sanitized}");
    assert_eq!(
        sanitized[FAILURE_KIND_FIELD], "login_expired",
        "{sanitized}"
    );
    assert_eq!(
        sanitized["data"]["message"], "登录已失效，需要重新登录",
        "{sanitized}"
    );
    assert_no_markup(sanitized["data"]["message"].as_str().unwrap_or_default());
}

/// 用例 3：多值 `WWW-Authenticate`（`Basic realm="x"` + `Bearer invalid_token`）拼成
/// 逗号列表后，JSON 分支同样能读出 Bearer 段。
#[test]
fn json_401_with_multi_value_www_authenticate_promotes_embedded_html() {
    let joined = r#"Basic realm="x", Bearer realm="copilot", error="invalid_token""#;
    let payload = json!({"code": 401, "message": APISIX_401_HTML});
    let sanitized = sanitize_error_payload(401, payload, Some(joined));

    assert_eq!(sanitized["code"], 401, "{sanitized}");
    assert_eq!(
        sanitized[FAILURE_KIND_FIELD], "login_expired",
        "{sanitized}"
    );
    assert_no_markup(sanitized["message"].as_str().unwrap_or_default());

    // 只有非 Bearer 的挑战：不得升级（与 `failure_response_with_auth` 同一份判据）。
    let payload = json!({"code": 401, "message": APISIX_401_HTML});
    let kept = sanitize_error_payload(401, payload, Some(r#"Basic realm="x""#));
    assert_eq!(kept[FAILURE_KIND_FIELD], "gateway_html", "{kept}");
}

/// 用例 4（负向不退化）：401 但**没有** `WWW-Authenticate` 时仍是 `gateway_html`；
/// 非 401 的 403 / 502 即使带 Bearer 头也不升级。
#[test]
fn json_embedded_gateway_html_without_bearer_signal_stays_gateway_html() {
    for (status, auth) in [
        (401, None),
        (401, Some("")),
        (401, Some(r#"Bearer realm="copilot""#)),
        (401, Some(r#"Bearer error="invalid_request""#)),
        (403, Some(APISIX_BEARER_INVALID_TOKEN_AUTH)),
        (502, Some(APISIX_BEARER_INVALID_TOKEN_AUTH)),
        (500, None),
    ] {
        let payload = json!({"code": status, "message": APISIX_401_HTML});
        let sanitized = sanitize_error_payload(status, payload, auth);
        assert_eq!(sanitized["code"], status, "status={status} auth={auth:?}");
        assert_eq!(
            sanitized[FAILURE_KIND_FIELD], "gateway_html",
            "status={status} auth={auth:?}：{sanitized}"
        );
        assert!(
            sanitized["message"]
                .as_str()
                .unwrap_or_default()
                .contains("代理或网关"),
            "status={status} auth={auth:?}：{sanitized}"
        );
    }
}

/// 用例 5：401 + Bearer 信号，但正文是普通官方业务 JSON（无网页标记）→ 逐字保留，
/// 不打 `failureKind`、不升级。
#[test]
fn json_401_with_bearer_signal_keeps_plain_official_message() {
    let payload = json!({
        "code": 401,
        "message": "登录状态已失效，请重新登录",
        "data": {"code": 401, "msg": "expired"},
    });
    let sanitized =
        sanitize_error_payload(401, payload.clone(), Some(APISIX_BEARER_INVALID_TOKEN_AUTH));
    assert_eq!(sanitized, payload, "官方人话必须逐字保留");
    assert!(sanitized.get(FAILURE_KIND_FIELD).is_none());
    assert!(!is_html_failure(&sanitized));

    // 业务码在 `data.code` 里、顶层没有网页标记：同样不动。
    let nested = json!({"data": {"code": 401, "message": "invalid token"}});
    assert_eq!(
        sanitize_error_payload(401, nested.clone(), Some(APISIX_BEARER_INVALID_TOKEN_AUTH)),
        nested
    );
}

/// 用例 6（端到端）：`http_request` 把响应头传进 JSON 净化分支——这正是原始缺陷所在。
#[tokio::test]
async fn http_request_promotes_json_embedded_html_on_401_with_bearer_header() {
    let body = json!({"code": 401, "message": APISIX_401_HTML}).to_string();
    let headers = format!("WWW-Authenticate: {APISIX_BEARER_INVALID_TOKEN_AUTH}\r\n");
    let (addr, server) =
        spawn_http_response_once("401 Authorization Required", &headers, &body).await;

    let url = format!("http://{addr}/v2/billing/meter");
    let result = http_request(&url, "GET", None, None).await;
    server.await.expect("server task finished");

    assert_eq!(result["code"], 401, "{result}");
    assert_eq!(result[FAILURE_KIND_FIELD], "login_expired", "{result}");
    assert_eq!(result["message"], "登录已失效，需要重新登录", "{result}");
    assert_eq!(result[HTTP_STATUS_FIELD], 401, "{result}");
}

/// 用例 6b（端到端负向）：同一份 JSON 内嵌网页，但没有 Bearer 头 → 仍是 `gateway_html`。
#[tokio::test]
async fn http_request_keeps_json_embedded_html_without_bearer_header_as_gateway_html() {
    let body = json!({"code": 401, "message": APISIX_401_HTML}).to_string();
    let (addr, server) = spawn_http_response_once("401 Authorization Required", "", &body).await;

    let url = format!("http://{addr}/v2/billing/meter");
    let result = http_request(&url, "GET", None, None).await;
    server.await.expect("server task finished");

    assert_eq!(result["code"], 401, "{result}");
    assert_eq!(result[FAILURE_KIND_FIELD], "gateway_html", "{result}");
    assert_eq!(result[HTTP_STATUS_FIELD], 401, "{result}");
}

// ---------------------------------------------------------------------------
// issue #202 第 3 条：`norm_ts` 必须把「占位 0」当成「没有这个时间」
// ---------------------------------------------------------------------------

/// `0` / 负数 / 非有限值 / 非法字符串都返回 `None`；秒与毫秒口径保持原样。
#[test]
fn norm_ts_treats_zero_and_negative_as_absent() {
    use super::store::norm_ts;

    // 合法值：10 位秒 → 毫秒；13 位毫秒原样；数字字符串同样认。
    assert_eq!(
        norm_ts(Some(&json!(1_700_000_000i64))),
        Some(1_700_000_000_000)
    );
    assert_eq!(
        norm_ts(Some(&json!(1_700_000_000_000i64))),
        Some(1_700_000_000_000)
    );
    assert_eq!(
        norm_ts(Some(&json!("1700000000"))),
        Some(1_700_000_000_000),
        "数字字符串按秒换算"
    );

    // 占位与脏值：一律「没有这个时间」。
    for value in [
        json!(0),
        json!(0.0),
        json!("0"),
        json!(-1),
        json!(-1_700_000_000i64),
        json!(""),
        json!("not-a-number"),
        json!("NaN"),
        json!(null),
        json!(true),
        json!({}),
    ] {
        assert_eq!(
            norm_ts(Some(&value)),
            None,
            "必须是 None（不许把 0/负数当有效时刻）：{value}"
        );
    }
    assert_eq!(norm_ts(None), None);
}
