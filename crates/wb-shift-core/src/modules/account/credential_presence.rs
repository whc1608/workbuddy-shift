//! 「账号到底还有没有登录凭据」的**唯一判据**。
//!
//! # 为什么需要这一处
//!
//! [`super::build_auth_headers`] 在没有 `access_token` 时会兜底成空 `Bearer `
//! （`get_str(..).unwrap_or_default()`），请求照样发出去。网关对空凭据回的是整页 HTML，
//! `config/failure.rs` 只能把它判成 [`crate::modules::config::FailureKind::GatewayHtml`]，
//! 界面于是显示「服务端返回了网页而不是数据，可能是代理或网关拦截」——用户被引去查代理，
//! 而真因是账号库里**连一个 token 都没有**（`credentialKind` 变成 `missing`）。
//!
//! 修法是「发起请求之前先判有没有凭据」。会带账号凭据发请求的模块有四家（积分 `credits`、
//! 签到 `checkin`、旅行 `travel`、令牌刷新 `refresh`），判据必须只有**一份**：四份手写判定
//! 迟早会分裂成「积分说没有、旅行说有」这种更难定位的状态，而这正是本轮要收口的东西。
//!
//! 当前接入的是前三家（`credits/http.rs` + `credits/mod.rs`、`checkin/status.rs`、
//! `travel/config.rs`）。**`refresh` 刻意不接**：刷新路径对「没有凭据」已有自己的结论
//! （`needs_relogin` / `needs_relogin_reason`），而且它正是把过期账号救回来的那条路，
//! 在前面拦一道会让账号永远自愈不了；它需要的是「能不能刷」而不是「有没有」。
//!
//! # 为什么放在 `account/` 而不是某个业务模块
//!
//! 这是账号凭据的**存在性**问题，属于账号域；积分只是第一个踩到坑的调用方。放这里也不会
//! 引入循环依赖——`account` 只依赖 `config` / `variant`，不反向依赖任何业务模块，四个调用方
//! 都能 `use crate::modules::account::has_any_credential`。
//!
//! 各模块的**文案**仍然留在自己模块内（`credits` 是「重新登录后再查看积分」、`checkin` 是
//! 「无法签到」、`travel` 是「无法进行派猫猫旅行」）：同一个事实在不同场景要给出不同的下一步。
//!
//! # 判据边界（动这段之前先读完）
//!
//! - **不判过期**：`expiresAt` 已经过去的令牌仍然要发出去，让既有的「401 → 刷新 → 重试一次」
//!   链路自己决定。那是另一档失败（`login_expired` / 刷新失败），文案也不同；把过期算成
//!   「没有凭据」会让本来能自愈的账号被前置拦住、永远自愈不了。**不要顺手把过期判断塞进来**
//!   ——这条边界由 `account::tests::credential_presence` 的用例守住；
//! - **不判吊销**：`needs_relogin` / `needs_relogin_reason` 是刷新侧的结论，与「压根没有凭据」
//!   是两件事，两条路径的处置也不同（前者不再发请求并等重登，后者提示用户去重登）；
//! - **不判加密信封**：`at_rest::resolve_or_envelope_error` 在调用链更早处给出更具体的信封
//!   提示（issue #94）。信封值本身是**非字符串**，按本判据会自然算作「没有」，但调用点的
//!   短路必须排在信封判定**之后**，否则用户看到的是泛化的「没有凭据」而不是「解开加密信封
//!   失败」，把可诊断信息盖掉了；
//! - **不放宽成只判 `access_token`**：有 `refresh_token` 就能续期，`ensure_fresh_token` 还有
//!   一次自愈机会；只看 AT 会把「令牌刚过期、RT 还在」的账号误报成「没有凭据」，
//!   那正是这条判据要避免的假话。

use serde_json::Value;

/// 账号是否**至少持有一个**登录凭据（`access_token` 或 `refresh_token` 任一为非空字符串）。
///
/// 返回 `false` 即表示「连一个凭据都没有」：调用方应在**发起任何请求之前**短路，
/// 并给出该模块自己的可行动文案（含「重新登录」，不得出现「代理」「网关」这类指错方向的说法）。
///
/// 判据刻意很窄，逐条对应上面的边界说明：
/// - `access_token` 非空字符串 → `true`（是否过期不在这里判）；
/// - `refresh_token` 非空字符串 → `true`（还能刷新一次，说「没有凭据」是假话）；
/// - 空串 / 纯空白 / `null` / 缺键 / 非字符串（如 `$wbEncrypted` 信封对象）→ 都不算有。
pub fn has_any_credential(account: &Value) -> bool {
    /// 单个字段是否是非空字符串；非字符串（信封对象）与空白串都算「没有」。
    fn has_token(account: &Value, field: &str) -> bool {
        account
            .get(field)
            .and_then(Value::as_str)
            .is_some_and(|token| !token.trim().is_empty())
    }
    has_token(account, "access_token") || has_token(account, "refresh_token")
}
