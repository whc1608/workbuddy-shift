//! 签到请求与状态判定：请求候选、状态查询、提交与结果判定。

use super::cycle::*;
use super::*;

pub(super) use crate::modules::config::is_unauthorized;

/// 该响应是否应在刷新/重试判定**之前**原样返回（国际版「未开启 / 未开放 / 已过期」类业务码）。
///
/// 这类提示是业务结果，不是鉴权失败；而 `is_unauthorized` 的弱关键字含「过期」，
/// 若不先短路就会白刷一次 token 并重发一次（刷新失败还会写 `needs_relogin`）。
/// 国内版不做任何短路，语义逐字不变。
pub(super) fn skips_refresh_before_retry(variant: WbVariant, resp: &Value) -> bool {
    if variant != WbVariant::Ai {
        return false;
    }
    let msg = resp
        .get("message")
        .or_else(|| resp.get("msg"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    is_inactive_message(msg)
}

#[cfg(test)]
pub(super) static CHECKIN_ENDPOINT_OVERRIDE: std::sync::Mutex<Option<(String, String)>> =
    std::sync::Mutex::new(None);

/// 账号没有任何可用登录凭据时的**可行动**文案（不把用户引向代理 / 网关）。
///
/// 判据见 [`has_any_credential`]（与积分 / 旅行共用同一份实现）。文案留在本模块：
/// 签到场景的下一步是「重新登录后签到」，与「查看积分」不是同一句话。
pub(super) const MISSING_CREDENTIAL_MESSAGE: &str =
    "该账号没有可用的登录凭据，无法签到，请重新登录";

#[cfg(test)]
fn test_checkin_endpoint(account: &Value) -> Option<String> {
    // `CHECKIN_ENDPOINT_OVERRIDE` 是单测的注入点：中毒只可能来自用例自身 panic，
    // 取回内部值继续用即可（不涉及任何业务状态），因此走 `recover`。
    let guard = crate::modules::locks::recover(&CHECKIN_ENDPOINT_OVERRIDE);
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
fn checkin_endpoint(account: &Value, variant: WbVariant) -> String {
    test_checkin_endpoint(account).unwrap_or_else(|| variant.api_endpoint().to_string())
}

#[cfg(not(test))]
fn checkin_endpoint(_account: &Value, variant: WbVariant) -> &'static str {
    variant.api_endpoint()
}

/// 发单次签到请求；遇到未授权且允许重试刷新时刷新一次并重试，返回 `(响应, 更新后账号)`。
async fn checkin_request_once_with_account(
    path: &str,
    account: Value,
    variant: WbVariant,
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
    let url = format!("{}{path}", checkin_endpoint(&working_account, variant));
    let headers = build_auth_headers(&working_account);
    let mut resp = http_request(&url, "POST", Some(json!({})), Some(&headers)).await;
    // 国际版「未开放 / 已过期」类业务码：直接返回，绝不刷新、绝不重试。
    if skips_refresh_before_retry(variant, &resp) {
        return (resp, working_account);
    }
    if crate::modules::at_rest::is_temp(&working_account) {
        // 临时副本的令牌来自客户端：401 只重读 live 一次，**绝不**调刷新接口。
        if is_unauthorized(&resp) {
            if let Some(fresh) =
                crate::modules::at_rest::reread_after_unauthorized(&working_account)
            {
                let headers = build_auth_headers(&fresh);
                resp = http_request(&url, "POST", Some(json!({})), Some(&headers)).await;
                working_account = fresh;
            }
        }
        return (resp, working_account);
    }
    if is_unauthorized(&resp)
        && crate::modules::refresh::should_retry_refresh_on_unauthorized(&working_account)
    {
        // 走 `refresh_after_unauthorized`（而不是直接 `refresh_account_token_with_trigger`）：
        // 401 强刷必须占用同一份 10 分钟预约、并留下候选快照，断路器才能判定
        // 「刷新成功但重试仍被拒」。
        if let Some(refreshed) = crate::modules::refresh::refresh_after_unauthorized(
            working_account.clone(),
            RefreshTrigger::Checkin,
        )
        .await
        {
            let revoked = crate::modules::refresh::refresh_result_is_revoked(&refreshed);
            working_account = refreshed;
            if !revoked {
                let headers = build_auth_headers(&working_account);
                resp = http_request(&url, "POST", Some(json!({})), Some(&headers)).await;
                // 刷新换来新凭据、重试仍 401/403 ⇒ 拒绝来自网关而非凭据过期（断路器上锁）。
                crate::modules::refresh::note_gateway_rejection(
                    &working_account,
                    path.rsplit('/').next().unwrap_or("checkin"),
                    None,
                    &resp,
                );
            }
        }
    }
    (resp, working_account)
}

/// 发单次签到请求；遇到未授权且允许重试刷新时刷新一次并重试。
#[cfg(test)]
pub(super) async fn checkin_request_once(path: &str, account: &Value, variant: WbVariant) -> Value {
    checkin_request_once_with_account(path, account.clone(), variant)
        .await
        .0
}

/// 发签到相关请求：路径候选按档位生成，**只有 404 才回落**到下一个候选。
///
/// 401/403（鉴权）、10085（网关指纹拦截）、`code=-1`（传输错误）都必须原样返回：
/// 它们不是路径问题，回落只会掩盖真因并多打一次无意义的请求。
async fn checkin_request(suffix: &str, mut account: Value) -> (Value, Value) {
    let variant = variant_of(&account);
    let paths = variant.billing_paths(&format!("{CHECKIN_API_PREFIX}{suffix}"));
    let mut last = json!({"code": -1, "message": "无可用签到路径"});
    for (index, path) in paths.iter().enumerate() {
        let (resp, next_account) = checkin_request_once_with_account(path, account, variant).await;
        account = next_account;
        if index + 1 == paths.len() || !is_route_missing(&resp) {
            return (resp, account);
        }
        last = resp;
    }
    (last, account)
}

/// 成功的状态响应 → 结果对象；非成功返回 None。
pub(super) fn status_from_response(resp: &Value) -> Option<Value> {
    let code = resp.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    if code != 0 && code != 200 {
        return None;
    }
    let data = resp.get("data").cloned().unwrap_or_else(|| json!({}));
    Some(json!({
        "ok": true,
        "todayCheckedIn": data.get("today_checked_in")
            .or_else(|| data.get("todayCheckedIn"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        "raw": data,
    }))
}

/// 查询签到状态（内部版，同时返回更新后的账号）；新接口 checkin-activity-status，
/// 失败回退 checkin-status。
pub(super) async fn get_checkin_status_with_account(account: Value) -> (Value, Value) {
    if variant_of(&account) == WbVariant::Cn {
        let (resp, account) = checkin_request("/checkin-activity-status", account).await;
        if let Some(status) = status_from_response(&resp) {
            return (status, account);
        }
        let (resp2, account) = checkin_request("/checkin-status", account).await;
        if let Some(status) = status_from_response(&resp2) {
            return (status, account);
        }
        let code2 = resp2.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
        return (
            json!({
                "ok": false,
                "error": resp2.get("message")
                    .or_else(|| resp2.get("msg"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(&format!("code={code2}"))
                    .to_string(),
            }),
            account,
        );
    }
    (
        json!({
            "ok": false,
            "statusUnsupported": true,
            "error": "该档位暂无签到状态接口",
        }),
        account,
    )
}

/// 查询签到状态：新接口 checkin-activity-status，失败回退 checkin-status。
///
/// `checkin-activity-status` / `checkin-status` 是**国内版专有**接口；国际版没有
/// 对应实现（也没有签到本身）。因此国际版不发起任何请求，直接返回
/// `statusUnsupported: true`；签到链路的其它入口在 `checkin_account` 处统一跳过。
pub async fn get_checkin_status(account: &Value) -> Value {
    get_checkin_status_with_account(account.clone()).await.0
}

/// 页面展示触发的状态查询遵守单账号开关；手动签到内部仍直接查询服务端。
pub async fn get_checkin_status_for_display(account: &Value) -> Value {
    with_auto_checkin_preference(account, &load_checkin_config(), get_checkin_status(account)).await
}

/// 国际版「功能不可用」类业务提示：签到活动未开启 / 未开放 / 已过期。
pub(super) fn is_inactive_message(message: &str) -> bool {
    let raw = message.to_lowercase();
    [
        "未开启",
        "未开放",
        "已过期",
        "inactive",
        "not enabled",
        "not available",
    ]
    .iter()
    .any(|keyword| raw.contains(keyword))
}

/// 执行签到（内部版，同时返回更新后的账号）。
pub(super) async fn perform_checkin_with_account(account: Value) -> (Value, Value) {
    let variant = variant_of(&account);
    let (resp, account) = checkin_request("/daily-checkin", account).await;
    let code = resp.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    if code == 0 || code == 200 {
        return (
            json!({"ok": true, "raw": resp.get("data").cloned().unwrap_or_else(|| json!({}))}),
            account,
        );
    }
    let msg = resp
        .get("message")
        .or_else(|| resp.get("msg"))
        .and_then(|v| v.as_str())
        .unwrap_or(&format!("code={code}"))
        .to_string();
    // 幂等业务码（已签到）保持既有 `already` 语义，两档位一致。
    if msg.contains("已签到") || msg.to_lowercase().contains("repeat") {
        return (
            json!({"ok": true, "already": true, "message": msg}),
            account,
        );
    }
    // 国际版「功能未开启 / 未开放 / 已过期 / inactive」= 该档位未开放签到，
    // 归类为新增结果 `inactive`：绝不伪造成 success。仅对国际版生效，
    // 国内版保持既有 error 归类（零回归）。
    if variant == WbVariant::Ai && is_inactive_message(&msg) {
        return (
            json!({"ok": false, "inactive": true, "message": msg}),
            account,
        );
    }
    (json!({"ok": false, "error": msg}), account)
}

/// 执行签到（POST daily-checkin）；服务端返回已签到提示按成功处理。
pub async fn perform_checkin(account: &Value) -> Value {
    perform_checkin_with_account(account.clone()).await.0
}

pub(super) fn decide_from_status(status: &Value) -> StatusDecision {
    // 没有状态查询接口的档位允许直接提交一次 daily-checkin，而不是把账号判成失败
    // 并让调度反复重试。安全性来自 daily-checkin 自身的幂等性——重复提交会返回
    // 「已签到」，因此这里不可能产生重复签到；结果也不会被伪造成 success。
    // 国际版当前在 `checkin_account` 入口即被跳过，此分支保留为防御。
    if status.get("statusUnsupported").and_then(Value::as_bool) == Some(true) {
        return StatusDecision::Submit;
    }
    if status.get("ok").and_then(Value::as_bool) != Some(true) {
        return StatusDecision::Error(
            status
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("查询签到状态失败")
                .to_string(),
        );
    }
    if status.get("todayCheckedIn").and_then(Value::as_bool) == Some(true) {
        StatusDecision::Already
    } else {
        StatusDecision::Submit
    }
}
