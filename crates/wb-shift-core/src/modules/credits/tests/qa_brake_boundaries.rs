// QA 独立验收的**防误伤边界**（主理人本轮最担心的部分），外加一条机制取证。
//
// 1. 闸门不能饿死账号：闸门锁住时 **401 路径增量为 0**，但定时保活
//    （`run_keepalive_cycle` → `refresh_account_token`，不经 401 预约）仍要刷 1 次；
// 2. 闸门不能影响吊销判定：刷新返回 revoked 时仍写 `needs_relogin`、**不得**上锁，
//    且该账号随后被保活直接跳过（`skipped.revoked`）；
// 3. 闸门不能影响 verify 自愈：带 `needs_relogin` 的账号 `should_verify_relogin` 不为 false；
// 4. 机制取证：临期账号的续期走 `ensure_fresh_token` 的惰性路径，**不经过闸门** ——
//    这是既有行为（不是本次改动引入），也是「6 小时最多一次」唯一管不到的入口。
//
// 判据一律用 `REFRESH_HTTP_CALLS`（`refresh_account_token_inner` 里、真正发请求前的计数器）
// 与桩计数双证，避免用「调用了哪个函数」当证据。

use std::collections::BTreeMap;

use crate::modules::refresh::REFRESH_HTTP_CALLS;
use crate::modules::refresh_audit::RefreshTrigger;

/// 闸门锁住时，401 路径必须被挡住，但**定时保活**必须照常续期。
#[tokio::test]
async fn qa_brake_keepalive_is_not_starved_by_gate() {
    let _env = crate::modules::TEST_ENV_LOCK.lock().await;
    let _sandbox = CreditsSandboxHome::new();
    let account_id = "qa-brake-boundary-keepalive";
    // 阶段一必须让账号「不缺也不临期」：`ensure_fresh_token` 的 `stale` 判据是
    // `expiresAt - now < lazy_refresh_hours * 3600_000`（出厂 24h），临期账号会在 401
    // 之前就被内联刷新一次，那样测到的是惰性续期而不是「闸门是否挡住 401 路径」。
    let healthy = qa_account(account_id, 27 * 24 * QA_HOUR_MS, QA_HOUR_MS);
    crate::modules::account::save_accounts(std::slice::from_ref(&healthy)).expect("写入沙箱账号库");
    crate::modules::config::save_checkin_config(&json!({
        "keepalive_days": 7,
        "keepalive_max_idle_hours": 720,
    }))
    .expect("写入沙箱保活配置");

    let refresh_hits = Arc::new(AtomicUsize::new(0));
    let (refresh_url, refresh_task) =
        qa_stub(200, qa_refresh_success(), Arc::clone(&refresh_hits)).await;
    let api_hits = Arc::new(AtomicUsize::new(0));
    let (api_base, api_task) = qa_stub(
        401,
        json!({"code": 401, "message": "unauthorized"}),
        Arc::clone(&api_hits),
    )
    .await;
    let _refresh_override =
        crate::modules::refresh::RefreshUrlOverrideForTest::set(account_id, refresh_url);
    let _api_override = CreditsApiBaseGuard::set(account_id, api_base.clone());

    // 直接把闸门写到盘上（模拟「6 小时前已被网关拒绝过」）：格式是公开的落盘契约。
    let mut gate = BTreeMap::new();
    gate.insert(account_id.to_string(), now_ms() + 6 * QA_HOUR_MS);
    qa_gate_write(&gate);
    let account = crate::modules::account::find_account(account_id).expect("读回沙箱账号");
    assert!(
        crate::modules::refresh::gateway_rejection_active(&account),
        "前置：闸门必须已对该账号生效"
    );

    // ① 闸门对 401 入口的直接判据：`refresh_after_unauthorized` 必须返回 None（不占预约、不发请求）。
    assert!(
        !crate::modules::refresh::should_retry_refresh_on_unauthorized(&account),
        "闸门锁住时 401 不得再触发刷新"
    );
    let refused = crate::modules::refresh::refresh_after_unauthorized(
        account.clone(),
        RefreshTrigger::Credits,
    )
    .await;
    assert!(refused.is_none(), "401 入口必须被闸门直接拒绝");

    // ② 完整一轮业务请求：**刷新请求增量必须为 0**（用发请求前的计数器取证）。
    let calls_before = REFRESH_HTTP_CALLS.load(Ordering::SeqCst);
    let (response, _) = qa_round(account_id, &api_base).await;
    assert_eq!(
        response["code"],
        json!(401),
        "本轮必须真的收到 401：{response}"
    );
    assert_eq!(
        REFRESH_HTTP_CALLS.load(Ordering::SeqCst) - calls_before,
        0,
        "401 路径的刷新请求增量必须是 0"
    );
    assert_eq!(refresh_hits.load(Ordering::SeqCst), 0, "桩侧同样应为 0");

    // ③ 主证据：定时保活绕开 401 预约，必须仍能续期 1 次（被闸门饿死就是 P0）。
    // 把账号改成「10 分钟后到期」：到期阈值 min(7d, 25%×寿命 1h10m) = 17.5 分钟 > 剩余 10 分钟
    // ⇒ 到期维度命中，且小于 3 天硬兜底，与「今天轮到哪一片」无关。
    let due = qa_account(account_id, 10 * 60 * 1000, QA_HOUR_MS);
    crate::modules::account::save_accounts(std::slice::from_ref(&due)).expect("改写成临期账号");
    let keeps_before = REFRESH_HTTP_CALLS.load(Ordering::SeqCst);
    let summary = crate::modules::refresh::run_keepalive_cycle().await;
    let keepalive_delta = REFRESH_HTTP_CALLS.load(Ordering::SeqCst) - keeps_before;
    assert_eq!(
        keepalive_delta, 1,
        "保活必须仍能续期 1 次（护栏下限；被闸门饿死就是 P0）：{summary}"
    );
    assert_eq!(summary["processed"], json!(1), "{summary}");
    assert_eq!(summary["candidates"], json!(1), "{summary}");
    assert_eq!(refresh_hits.load(Ordering::SeqCst), 1, "桩侧也应看到 1 次");
    let stored = crate::modules::account::find_account(account_id).expect("账号仍在库里");
    assert!(
        stored.get("refresh_failed_at").is_none(),
        "保活成功不得留下失败诊断：{stored}"
    );
    println!(
        "boundary-keepalive: 401_delta=0 keepalive_delta=1 api_hits={} gate_still_armed={}",
        api_hits.load(Ordering::SeqCst),
        crate::modules::refresh::gateway_rejection_active(&stored)
    );

    api_task.abort();
    refresh_task.abort();
}

/// 刷新返回吊销（code=12153）时：仍写 `needs_relogin`、**不上锁**，且随后被保活跳过。
#[tokio::test]
async fn qa_brake_revoked_still_marks_relogin_and_never_arms_gate() {
    let _env = crate::modules::TEST_ENV_LOCK.lock().await;
    let _sandbox = CreditsSandboxHome::new();
    let account_id = "qa-brake-boundary-revoked";
    crate::modules::account::save_accounts(&[qa_account(
        account_id,
        27 * 24 * QA_HOUR_MS,
        QA_HOUR_MS,
    )])
    .expect("写入沙箱账号库");
    crate::modules::config::save_checkin_config(&json!({
        "keepalive_days": 7,
        "keepalive_max_idle_hours": 720,
    }))
    .expect("写入沙箱保活配置");

    let refresh_hits = Arc::new(AtomicUsize::new(0));
    let (refresh_url, refresh_task) = qa_stub(
        401,
        json!({"code": 12153, "message": "invalid_grant: refresh token revoked"}),
        Arc::clone(&refresh_hits),
    )
    .await;
    let api_hits = Arc::new(AtomicUsize::new(0));
    let (api_base, api_task) = qa_stub(
        401,
        json!({"code": 401, "message": "unauthorized"}),
        Arc::clone(&api_hits),
    )
    .await;
    let _refresh_override =
        crate::modules::refresh::RefreshUrlOverrideForTest::set(account_id, refresh_url);
    let _api_override = CreditsApiBaseGuard::set(account_id, api_base.clone());

    let (response, working) = qa_round(account_id, &api_base).await;
    assert_eq!(response["code"], json!(401));
    assert_eq!(
        refresh_hits.load(Ordering::SeqCst),
        1,
        "吊销判定需要一次真实刷新"
    );
    assert!(
        crate::modules::refresh::refresh_result_is_revoked(&working),
        "刷新返回 12153 必须被判成吊销"
    );
    let stored = crate::modules::account::find_account(account_id).expect("账号仍在库里");
    assert_eq!(
        stored["needs_relogin"],
        json!(true),
        "吊销必须仍写 needs_relogin：{stored}"
    );
    assert!(
        stored["needs_relogin_reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("12153")),
        "吊销原因必须保留上游业务码：{stored}"
    );
    assert!(
        !crate::modules::refresh::gateway_rejection_active(&stored),
        "吊销不是网关拒绝，不得上锁"
    );
    let gate = qa_gate_read();
    assert!(
        !gate.contains_key(account_id),
        "闸门文件里不得出现被吊销账号：{gate:?}"
    );
    let rows = qa_audit_rows();
    assert_eq!(
        qa_count_outcome(&rows, "gateway_rejected"),
        0,
        "吊销不得写 gateway_rejected 审计：{rows:?}"
    );
    assert_eq!(qa_count_outcome(&rows, "revoked"), 1, "{rows:?}");
    assert_eq!(
        qa_count_gateway_notes(&qa_notifications()),
        0,
        "吊销不得发网关拒绝通知"
    );

    // 吊销后的账号必须被保活**直接跳过**（`keepalive_skip_reason` 在 has_relogin_marker 处早返回）。
    let keeps_before = REFRESH_HTTP_CALLS.load(Ordering::SeqCst);
    let summary = crate::modules::refresh::run_keepalive_cycle().await;
    assert_eq!(
        REFRESH_HTTP_CALLS.load(Ordering::SeqCst) - keeps_before,
        0,
        "带 needs_relogin 的账号不得被保活刷新：{summary}"
    );
    assert_eq!(summary["skipped"]["revoked"], json!(1), "{summary}");
    assert_eq!(summary["processed"], json!(0), "{summary}");
    assert_eq!(refresh_hits.load(Ordering::SeqCst), 1, "桩侧也不该多出请求");

    api_task.abort();
    refresh_task.abort();
    println!(
        "boundary-revoked: refresh_hits=1 needs_relogin=true gate_empty={} audit_revoked=1 keepalive_skipped_revoked=1",
        gate.is_empty()
    );
}

/// 带 `needs_relogin` 的账号仍按退避被复核：闸门只挡 401 路径，不影响 `should_verify_relogin`。
#[tokio::test]
async fn qa_brake_verify_selfheal_is_unaffected_by_gate() {
    let _env = crate::modules::TEST_ENV_LOCK.lock().await;
    let _sandbox = CreditsSandboxHome::new();
    let now = now_ms();
    let account_id = "qa-brake-boundary-verify";

    let mut gate = BTreeMap::new();
    gate.insert(account_id.to_string(), now + 6 * QA_HOUR_MS);
    qa_gate_write(&gate);

    // 未确认吊销的标记（原因不以「续期被拒（code=」开头），且复核冷却（60s）已过。
    let pending = json!({
        "id": account_id,
        "needs_relogin": true,
        "needs_relogin_reason": "缺少 refresh token",
        "needs_relogin_checked_at": now - 10 * 60 * 1000,
        "needs_relogin_fail_count": 1,
    });
    assert!(
        crate::modules::refresh::gateway_rejection_active(&pending),
        "前置：闸门必须已对该账号生效"
    );
    assert!(
        crate::modules::refresh::should_verify_relogin(&pending, now),
        "闸门不得阻止带标记账号的自愈复核"
    );
    assert!(
        !crate::modules::refresh::should_retry_refresh_on_unauthorized(&pending),
        "但 401 路径仍必须被闸门挡住（两者互不遮蔽）"
    );

    // 退避阶梯仍生效：fail_count 升到 9 → 冷却 6 小时，刚复核过 10 分钟 → 不该复核。
    let backed_off = json!({
        "id": account_id,
        "needs_relogin": true,
        "needs_relogin_reason": "缺少 refresh token",
        "needs_relogin_checked_at": now - 10 * 60 * 1000,
        "needs_relogin_fail_count": 9,
    });
    assert!(
        !crate::modules::refresh::should_verify_relogin(&backed_off, now),
        "退避窗口内的账号不该被复核（与闸门无关）"
    );
    // 已确认吊销（原因带上游码前缀）→ 永不复核，必须由用户重登。
    let confirmed = json!({
        "id": account_id,
        "needs_relogin": true,
        "needs_relogin_reason": "续期被拒（code=12153）：invalid_grant",
        "needs_relogin_checked_at": now - 10 * 60 * 1000,
        "needs_relogin_fail_count": 1,
    });
    assert!(
        !crate::modules::refresh::should_verify_relogin(&confirmed, now),
        "已确认吊销不该再被自动复核"
    );
    println!("boundary-verify: pending=true backed_off=false confirmed=false gate_armed=true");
}

/// 机制取证：**临期账号的续期走 `ensure_fresh_token` 的惰性路径，不经过闸门**。
///
/// 这条不是需求，是记录既有耦合（也是「6 小时最多一次」唯一管不到的入口）：
/// 闸门锁住 + 令牌临期时，一轮业务请求仍会产生 1 次刷新，且这 1 次**不是** 401 触发的
/// —— 证据是 `refresh_after_unauthorized` 同时返回 `None`。
#[tokio::test]
async fn qa_brake_lazy_refresh_runs_before_gate_and_is_not_401_triggered() {
    let _env = crate::modules::TEST_ENV_LOCK.lock().await;
    let _sandbox = CreditsSandboxHome::new();
    let account_id = "qa-brake-boundary-lazy";
    // 10 分钟后到期（远小于 lazy_refresh_hours=24h）⇒ 惰性路径必刷。
    crate::modules::account::save_accounts(&[qa_account(account_id, 10 * 60 * 1000, QA_HOUR_MS)])
        .expect("写入沙箱账号库");

    let refresh_hits = Arc::new(AtomicUsize::new(0));
    let (refresh_url, refresh_task) =
        qa_stub(200, qa_refresh_success(), Arc::clone(&refresh_hits)).await;
    let api_hits = Arc::new(AtomicUsize::new(0));
    let (api_base, api_task) = qa_stub(
        401,
        json!({"code": 401, "message": "unauthorized"}),
        Arc::clone(&api_hits),
    )
    .await;
    let _refresh_override =
        crate::modules::refresh::RefreshUrlOverrideForTest::set(account_id, refresh_url);
    let _api_override = CreditsApiBaseGuard::set(account_id, api_base.clone());

    let mut gate = BTreeMap::new();
    gate.insert(account_id.to_string(), now_ms() + 6 * QA_HOUR_MS);
    qa_gate_write(&gate);
    let account = crate::modules::account::find_account(account_id).expect("读回沙箱账号");
    assert!(crate::modules::refresh::gateway_rejection_active(&account));
    assert!(
        crate::modules::refresh::refresh_after_unauthorized(account, RefreshTrigger::Credits)
            .await
            .is_none(),
        "闸门必须拒绝 401 入口"
    );

    let (response, _) = qa_round(account_id, &api_base).await;
    assert_eq!(response["code"], json!(401), "{response}");
    assert_eq!(
        refresh_hits.load(Ordering::SeqCst),
        1,
        "临期账号会被 ensure_fresh_token 惰性刷新 1 次（不经过闸门）"
    );
    assert_eq!(
        api_hits.load(Ordering::SeqCst),
        1,
        "401 路径被闸门挡住，所以只有首发请求这一次业务调用"
    );
    println!("boundary-lazy: lazy_refresh=1 gate_refused_401=true api_hits=1");

    api_task.abort();
    refresh_task.abort();
}
