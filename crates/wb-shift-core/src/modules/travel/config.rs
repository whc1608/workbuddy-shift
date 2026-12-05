//! 旅行请求与配置：档位能力过滤、请求封装（配置/状态/出发/领取）与取数。

use super::status::*;
use super::*;

/// 档位不支持成长中心时的统一短路结果（design D7：国际版无派猫猫旅行）。
///
/// 直接返回而不发请求、不写缓存：否则后台循环会持续对国际版账号打无效请求，
/// 并把脏数据写进 `travel_cache.json`。
pub fn unsupported_variant_skip() -> Value {
    json!({"status": "skipped", "reason": "unsupported_variant"})
}

/// 只保留支持成长中心（派猫猫旅行）的账号。
pub(super) fn travel_capable_accounts(accounts: Vec<Value>) -> Vec<Value> {
    accounts
        .into_iter()
        .filter(|account| variant_of(account).supports_travel())
        .collect()
}

pub(super) fn build_travel_headers(account: &Value) -> HashMap<String, String> {
    let mut headers = build_auth_headers(account);
    headers.insert("x-client-platform".to_string(), "web".to_string());
    headers.insert("origin".to_string(), WORKBUDDY_API_ENDPOINT.to_string());
    headers.insert(
        "referer".to_string(),
        format!("{WORKBUDDY_API_ENDPOINT}/profile/growth-center"),
    );
    headers
}

#[cfg(test)]
pub(super) static TRAVEL_ENDPOINT_OVERRIDE: std::sync::Mutex<Option<(String, String)>> =
    std::sync::Mutex::new(None);

#[cfg(test)]
fn test_travel_endpoint(account: &Value) -> Option<String> {
    // `TRAVEL_ENDPOINT_OVERRIDE` 是单测的注入点：中毒只可能来自用例自身 panic，
    // 取回内部值继续用即可（不涉及任何业务状态），因此走 `recover`。
    let guard = crate::modules::locks::recover(&TRAVEL_ENDPOINT_OVERRIDE);
    let (key, endpoint) = guard.as_ref()?;
    let matched = ["id", "uid"].iter().any(|field| {
        account
            .get(*field)
            .and_then(Value::as_str)
            .is_some_and(|value| value == key)
    });
    matched.then(|| endpoint.clone())
}

#[cfg(test)]
fn travel_endpoint(account: &Value) -> String {
    test_travel_endpoint(account).unwrap_or_else(|| WORKBUDDY_API_ENDPOINT.to_string())
}

#[cfg(not(test))]
fn travel_endpoint(_account: &Value) -> &'static str {
    WORKBUDDY_API_ENDPOINT
}

pub(super) use crate::modules::config::is_unauthorized;

fn travel_hop(path: &str) -> &'static str {
    if path.ends_with("/config") {
        "config"
    } else if path.ends_with("/status") {
        "status"
    } else if path.ends_with("/depart") {
        "dispatch"
    } else if path.ends_with("/claim") {
        "claim"
    } else {
        "other"
    }
}

async fn send_travel_request(
    account: &Value,
    url: &str,
    hop: &str,
    method: &str,
    body: Option<Value>,
) -> Value {
    let headers = build_travel_headers(account);
    let (response, status) =
        crate::modules::config::http_request_with_status(url, method, body, Some(&headers)).await;
    crate::modules::refresh_audit::record_unauthorized_hop(
        account, "travel", hop, status, &response,
    );
    response
}

/// 账号没有任何可用登录凭据时的**可行动**文案（不把用户引向代理 / 网关）。
///
/// 判据见 [`has_any_credential`]（与积分 / 签到共用同一份实现）。旅行链路（配置 / 状态 /
/// 派发 / 领奖）共用同一个请求出口，因此也只留一句覆盖全链路的话。
pub(super) const MISSING_CREDENTIAL_MESSAGE: &str =
    "该账号没有可用的登录凭据，无法进行派猫猫旅行，请重新登录";

/// 发旅行接口请求；遇到未授权且允许重试刷新时刷新一次并重试，返回 `(响应, 更新后账号)`。
async fn travel_request_with_account(
    path: &str,
    method: &str,
    body: Option<Value>,
    account: Value,
) -> (Value, Value) {
    // R6-06：先尝试用本机 live 凭据解出临时副本（写开关打开时才生效）；
    // 解不出来才回退信封提示（issue #94 的文案与形状逐字不变）。
    let resolved = match crate::modules::at_rest::resolve_or_envelope_error(
        &account,
        crate::modules::at_rest::AccessMode::Write,
    ) {
        Ok(temp) => temp,
        Err(err) => return (json!({"code": -2, "message": err}), account),
    };
    let mut working_account = resolved.unwrap_or(account);
    // 凭据缺失（账号库里连一个 token 都没有）：**一个字节都不发**，直接给可行动文案。
    // 否则 `build_auth_headers` 会兜底成空 `Bearer`，网关回整页 HTML，被判成
    // `GatewayHtml`，界面显示「可能是代理或网关拦截」——真因是没凭据，用户被引错方向。
    // 顺序必须在信封判定（上面的 `resolve_or_envelope_error`）**之后**：信封那条更具体。
    if !has_any_credential(&working_account) {
        return (
            json!({"code": -2, "message": MISSING_CREDENTIAL_MESSAGE}),
            working_account,
        );
    }
    let url = format!("{}{path}", travel_endpoint(&working_account));
    let hop = travel_hop(path);
    let mut resp = send_travel_request(&working_account, &url, hop, method, body.clone()).await;
    if crate::modules::at_rest::is_temp(&working_account) {
        // 临时副本的令牌来自客户端：401 只重读 live 一次，**绝不**调刷新接口。
        if is_unauthorized(&resp) {
            if let Some(fresh) =
                crate::modules::at_rest::reread_after_unauthorized(&working_account)
            {
                resp = send_travel_request(&fresh, &url, hop, method, body).await;
                working_account = fresh;
            }
        }
        return (resp, working_account);
    }
    if is_unauthorized(&resp) {
        if let Some(refreshed) = crate::modules::refresh::refresh_after_unauthorized(
            working_account.clone(),
            RefreshTrigger::Travel,
        )
        .await
        {
            let revoked = crate::modules::refresh::refresh_result_is_revoked(&refreshed);
            working_account = refreshed;
            if !revoked {
                resp = send_travel_request(&working_account, &url, hop, method, body).await;
                // 刷新换来新凭据、重试仍 401/403 ⇒ 拒绝来自网关而非凭据过期（断路器上锁）。
                crate::modules::refresh::note_gateway_rejection(&working_account, hop, None, &resp);
            }
        }
    }
    (resp, working_account)
}

/// 发旅行接口请求；遇到未授权且允许重试刷新时刷新一次并重试。
#[cfg(test)]
pub(super) async fn travel_request(
    path: &str,
    method: &str,
    body: Option<Value>,
    account: &Value,
) -> Value {
    travel_request_with_account(path, method, body, account.clone())
        .await
        .0
}

pub(super) fn resp_error(resp: &Value, fallback_code: i64) -> String {
    resp.get("message")
        .or_else(|| resp.get("msg"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("code={fallback_code}"))
}

/// 读取旅行配置（地点列表等）。返回 `({ ok, enabled, locations: [{ id, name }] }, 更新后账号)`。
pub(super) async fn fetch_travel_config(account: Value) -> (Value, Value) {
    let (resp, account) =
        travel_request_with_account(&format!("{TRAVEL_API_PREFIX}/config"), "GET", None, account)
            .await;
    let code = resp.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    if code == 0 || code == 200 {
        let data = resp.get("data").cloned().unwrap_or_else(|| json!({}));
        let enabled_flag = data.get("enabled").and_then(Value::as_bool).unwrap_or(true);
        let locations: Vec<Value> = data
            .get("locations")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|l| {
                json!({
                    "id": l.get("id").cloned().unwrap_or(Value::Null),
                    "name": l.get("name").and_then(Value::as_str).unwrap_or(""),
                })
            })
            .collect();
        return (
            json!({
                "ok": true,
                "enabled": enabled_flag && !locations.is_empty(),
                "locations": locations,
            }),
            account,
        );
    }
    (
        json!({
            "ok": false,
            "error": resp_error(&resp, code),
        }),
        account,
    )
}

/// 读取当前旅行状态。缺 state / 未知 state 视为失败，避免被当成 idle 后误标已领取。
///
/// 官方以 `data.state` + `data.daily_limit_reached` 判断能否派出：
/// arrived → 领奖；traveling → 等待；idle 且未达每日上限 → 可 depart。
pub(super) async fn fetch_travel_status(account: Value) -> (Value, Value) {
    let (resp, account) =
        travel_request_with_account(&format!("{TRAVEL_API_PREFIX}/status"), "GET", None, account)
            .await;
    let code = resp.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    if code == 0 || code == 200 {
        let data = resp.get("data").cloned().unwrap_or_else(|| json!({}));
        let raw_state = data.get("state").and_then(Value::as_str);
        let Some(state) = parse_travel_state(raw_state) else {
            return (
                json!({
                    "ok": false,
                    "error": match raw_state {
                        Some(value) if !value.trim().is_empty() => format!("unknown travel state: {value}"),
                        _ => "missing travel state".to_string(),
                    },
                }),
                account,
            );
        };
        return (
            json!({
                "ok": true,
                "state": state,
                "locationId": data
                    .get("location")
                    .and_then(|l| l.get("id"))
                    .cloned()
                    .unwrap_or(Value::Null),
                "departAt": data.get("depart_at").and_then(Value::as_i64).unwrap_or(0),
                "arriveAt": data.get("arrive_at").and_then(Value::as_i64).unwrap_or(0),
                "dailyLimitReached": data.get("daily_limit_reached").and_then(Value::as_bool).unwrap_or(false),
                "buddyId": data.get("buddy_id").and_then(Value::as_i64).unwrap_or(0),
                "recordId": data.get("record_id").and_then(Value::as_i64).unwrap_or(0),
                "serverNow": data.get("server_now").and_then(Value::as_i64).unwrap_or(0),
                "locationName": data
                    .get("location")
                    .and_then(|location| location.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or(""),
                "rewardCredit": data.get("reward_credit").cloned().unwrap_or(Value::Null),
            }),
            account,
        );
    }
    (
        json!({
            "ok": false,
            "error": resp_error(&resp, code),
        }),
        account,
    )
}

/// 派猫猫旅行（depart）。返回 `({ ok, state } | { ok:false, message }, 更新后账号)`。
pub(super) async fn depart_travel(account: Value, location_id: &Value) -> (Value, Value) {
    let (resp, account) = travel_request_with_account(
        &format!("{TRAVEL_API_PREFIX}/depart"),
        "POST",
        Some(json!({ "location_id": location_id })),
        account,
    )
    .await;
    let code = resp.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    if code == 0 || code == 200 {
        let data = resp.get("data").cloned().unwrap_or_else(|| json!({}));
        return (
            json!({
                "ok": true,
                "state": data.get("state").and_then(Value::as_str).unwrap_or("traveling"),
            }),
            account,
        );
    }
    (
        json!({
            "ok": false,
            "code": code,
            "message": resp_error(&resp, code),
        }),
        account,
    )
}

/// 领取旅行奖励（state==='arrived' 时调用）。返回 `({ ok, rewardCredit } | { ok:false, message }, 更新后账号)`。
pub(super) async fn claim_travel(account: Value, record_id: i64) -> (Value, Value) {
    let payload = if record_id > 0 {
        json!({ "record_id": record_id })
    } else {
        json!({})
    };
    let (resp, account) = travel_request_with_account(
        &format!("{TRAVEL_API_PREFIX}/claim"),
        "POST",
        Some(payload),
        account,
    )
    .await;
    let code = resp.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    if code == 0 || code == 200 {
        let data = resp.get("data").cloned().unwrap_or_else(|| json!({}));
        let reward_credit = data
            .get("reward_credit")
            .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)));
        return (
            json!({ "ok": true, "rewardCredit": reward_credit }),
            account,
        );
    }
    (
        json!({
            "ok": false,
            "code": code,
            "message": resp_error(&resp, code),
        }),
        account,
    )
}

#[cfg(test)]
mod audit_tests {
    use super::*;

    #[test]
    fn refresh_audit_identifies_travel_request_hops() {
        assert_eq!(travel_hop(&format!("{TRAVEL_API_PREFIX}/config")), "config");
        assert_eq!(travel_hop(&format!("{TRAVEL_API_PREFIX}/status")), "status");
        assert_eq!(
            travel_hop(&format!("{TRAVEL_API_PREFIX}/depart")),
            "dispatch"
        );
    }
}
