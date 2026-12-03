//! 凭据缺失的**前置判定**：账号连一个 token 都没有时，请求根本不发。
//!
//! # 为什么需要这个模块
//!
//! `build_auth_headers` 在没有 `access_token` 时会兜底成空 `Bearer `
//! （`get_str(..).unwrap_or_default()`），请求照样发出去，网关于是回一张 HTML 错误页；
//! `config/failure.rs` 的分类器只能把它判成 `GatewayHtml`，界面就显示「服务端返回了网页
//! 而不是数据，可能是代理或网关拦截」——用户被引去查代理，而真因是**请求没带凭据**
//! （账号库里的 token 被删掉，`credentialKind` 变成 `missing`）。
//!
//! 修法是在发请求**之前**短路，并且文案要可行动（去重新登录），不能沿用网关页那一档。
//!
//! # 为什么单独成文件
//!
//! `credits/http.rs` 已经在 500 行线附近，而这条判定既不依赖请求构造，也不依赖响应解析：
//! 它只读账号对象。独立成模块后，`http.rs`（请求出口）与 `credits/mod.rs`（查询入口）都复用它。
//! 判定本身（「有没有凭据」）在 `account::credential_presence`，与签到 / 旅行共用一份实现；
//! 本文件只保留积分场景的文案与结果形状。
//!
//! # 与相邻判定的边界
//!
//! - **判据在 `account::has_any_credential`**：本模块只保留积分场景的**文案**与
//!   **结果形状**。判定本身与签到、旅行共用同一份实现（见
//!   `account::credential_presence`），否则三处手写判定迟早会分裂；
//! - **不判有效性**：过期 / 被吊销的令牌仍然要发出去，让既有的「401 → 刷新 → 重试一次」
//!   链路自己决定（那是另一档失败，文案也不同）；
//! - **不判加密信封**：`at_rest::resolve_or_envelope_error` 已经在调用链更早处给出信封提示；
//!   本模块只补「压根没有凭据」这一种，避免两条判定互相遮蔽；
//! - **不改 `FailureKind`**：`GatewayHtml` 仍然只给真正的网关页用。

use serde_json::{json, Value};

use super::credit_error_result;
use crate::modules::account::has_any_credential;

/// 账号没有任何可用登录凭据时的**可行动**文案（不把用户引向代理 / 网关）。
pub(super) const MISSING_CREDENTIAL_MESSAGE: &str =
    "该账号没有可用的登录凭据，请重新登录后再查看积分";

/// 账号是否**连一个凭据都没有**：没有则返回前置错误文案，有凭据则返回 `None`。
///
/// 判据见 [`has_any_credential`]（`access_token` / `refresh_token` 任一非空即放行；
/// 空串 / 纯空白 / 非字符串都算没有）。这里只负责套上积分场景的文案。
pub(super) fn missing_credential_message(account: &Value) -> Option<String> {
    if has_any_credential(account) {
        return None;
    }
    Some(MISSING_CREDENTIAL_MESSAGE.to_string())
}

/// 凭据缺失时的**上游响应位**替身：形状与 `authenticated_request` 的信封短路逐字段一致
/// （`{"code": -2, "message": …}`），因此 `response_error` / `credit_failure_result` 原样能用。
///
/// 刻意**不带** `failureKind` / `httpStatus`：那两个键的语义是「上游响应的分类结果」，
/// 本地根本没发出请求时不该伪造一个（伪造 `gateway_html` 正是本次要修的错误方向）。
pub(super) fn missing_credential_response(account: &Value) -> Option<Value> {
    missing_credential_message(account).map(|message| json!({"code": -2, "message": message}))
}

/// 凭据缺失时的**对外结果**（积分查询失败的既有形状，见 `credit_error_result`）。
///
/// 与信封短路那条逐字段相同：`{ok:false, accountId, accountName, error}`。
pub(super) fn missing_credential_result(account: &Value) -> Option<Value> {
    missing_credential_message(account).map(|message| credit_error_result(account, message))
}
