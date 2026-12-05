// QA 独立验收 A / B / C：单轮新证据、6 小时窗口、跨进程共享。
//
// A 单轮：一轮 401 → 一条 `gateway_rejected` 审计 + 一条网关拒绝通知 + 账号库不写 `needs_relogin`。
// B 窗口：t0 / +11m / +22m / +33m 各一轮（越过 10 分钟预约、仍在 6 小时内）→ 只刷新 1 次；
//         t0+6h+1s 第 5 轮 → 恢复刷新 1 次。
// C 跨进程：4 个**真子进程**各一轮 → 合计只刷新 1 次（闸门必须落盘共享）；把闸门到期时刻
//         前挪 7 小时后第 5 个子进程 → 再刷 1 次。

use std::time::Duration;

// ---------------------------------------------------------------------------
// A：单轮新证据
// ---------------------------------------------------------------------------

#[tokio::test]
async fn qa_brake_a_single_round_writes_gateway_rejected_audit_and_notification() {
    let _env = crate::modules::TEST_ENV_LOCK.lock().await;
    let _sandbox = CreditsSandboxHome::new();
    let account_id = "qa-brake-a";
    crate::modules::account::save_accounts(&[qa_account(
        account_id,
        27 * 24 * QA_HOUR_MS,
        QA_HOUR_MS,
    )])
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

    let (response, working) = qa_round(account_id, &api_base).await;
    assert_eq!(
        response["code"],
        json!(401),
        "本轮必须真的收到 401：{response}"
    );
    assert_eq!(
        refresh_hits.load(Ordering::SeqCst),
        1,
        "首发 401 应触发且只触发一次刷新"
    );
    assert!(
        !crate::modules::refresh::refresh_result_is_revoked(&working),
        "刷新成功了，本轮不得被判成吊销"
    );

    // 断言 1：审计恰一条 gateway_rejected，hop 是受控短串，且行内不含 URL/令牌/身份
    let rows = qa_audit_rows();
    assert_eq!(
        qa_count_outcome(&rows, "gateway_rejected"),
        1,
        "必须恰好一条 gateway_rejected 审计：{rows:?}"
    );
    let rejected = rows
        .iter()
        .find(|row| row["outcome"] == json!("gateway_rejected"))
        .expect("已断言存在");
    assert_eq!(rejected["httpStatus"], json!(401), "{rejected}");
    assert_eq!(rejected["account"], json!(1), "只写账号序号：{rejected}");
    let hop = rejected["hop"]
        .as_str()
        .expect("gateway_rejected 必须带 hop");
    assert_eq!(hop, "summary", "hop 必须是受控枚举：{rejected}");
    for forbidden in ["//", "?", "Bearer", account_id, "@", "www."] {
        assert!(
            !rejected.to_string().contains(forbidden),
            "审计行不得包含 {forbidden:?}：{rejected}"
        );
    }
    for field in [
        "access_token",
        "refresh_token",
        "refreshToken",
        "email",
        "nickname",
        "uid",
    ] {
        assert!(
            rejected.get(field).is_none(),
            "审计行不得含字段 {field}：{rejected}"
        );
    }
    assert_eq!(
        rejected["prevRtJti"],
        json!("old00001"),
        "jti 只留前 8 位：{rejected}"
    );
    let new_jti = rejected["newRtJti"]
        .as_str()
        .expect("刷新成功必须带 newRtJti");
    assert_eq!(new_jti.chars().count(), 8, "jti 只留前 8 位：{rejected}");

    // 断言 2：恰一条网关拒绝通知，正文不含身份信息
    let entries = qa_notifications();
    assert_eq!(
        qa_count_gateway_notes(&entries),
        1,
        "必须恰好一条网关拒绝通知：{entries:?}"
    );

    // 断言 3：结论只进审计与通知，不进账号库
    let stored = crate::modules::account::find_account(account_id).expect("账号仍在库里");
    assert!(
        stored.get("needs_relogin").is_none(),
        "网关拒绝不是登录失效，不得写 needs_relogin：{stored}"
    );
    assert!(
        !stored.to_string().contains("gateway"),
        "账号库不得出现 gateway 相关字段：{stored}"
    );

    // 断言 4：闸门落盘且含该账号；紧接着的第二轮不再刷新
    let gate = qa_gate_read();
    assert!(
        gate.contains_key(account_id),
        "闸门文件必须含该账号：{gate:?}"
    );
    let (second, _) = qa_round(account_id, &api_base).await;
    assert_eq!(second["code"], json!(401));
    assert_eq!(
        refresh_hits.load(Ordering::SeqCst),
        1,
        "闸门生效后第二轮不得再刷新"
    );

    api_task.abort();
    refresh_task.abort();
    println!(
        "A: refresh_hits=1 api_hits={} audit_gateway_rejected=1 hop={hop} notifications=1 gate_entries={}",
        api_hits.load(Ordering::SeqCst),
        gate.len()
    );
}

// ---------------------------------------------------------------------------
// B：6 小时窗口（区分「6 小时」与「10 分钟预约」的唯一手段）
// ---------------------------------------------------------------------------

#[tokio::test]
async fn qa_brake_b_window_is_six_hours_not_ten_minutes() {
    let _env = crate::modules::TEST_ENV_LOCK.lock().await;
    let _sandbox = CreditsSandboxHome::new();
    let account_id = "qa-brake-b";
    crate::modules::account::save_accounts(&[qa_account(
        account_id,
        27 * 24 * QA_HOUR_MS,
        QA_HOUR_MS,
    )])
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

    let clock = crate::modules::refresh::UnauthorizedClockForTest::set(std::time::Instant::now());
    for round in 1..=4u32 {
        if round > 1 {
            clock.advance(Duration::from_secs(11 * 60));
        }
        let (response, _) = qa_round(account_id, &api_base).await;
        assert_eq!(
            response["code"],
            json!(401),
            "第 {round} 轮必须是 401：{response}"
        );
    }
    assert!(
        api_hits.load(Ordering::SeqCst) >= 4,
        "业务桩只收到 {} 次请求，少于 4 轮 —— 本轮不构成证据",
        api_hits.load(Ordering::SeqCst)
    );
    assert_eq!(
        refresh_hits.load(Ordering::SeqCst),
        1,
        "33 分钟内（每轮 11 分钟）只允许 1 次刷新：10 分钟预约挡不住第 2 轮，只有 6 小时闸门能"
    );

    clock.advance(Duration::from_secs(6 * 60 * 60 - 33 * 60 + 1));
    let (response, _) = qa_round(account_id, &api_base).await;
    assert_eq!(
        response["code"],
        json!(401),
        "第 5 轮必须是 401：{response}"
    );
    assert_eq!(
        refresh_hits.load(Ordering::SeqCst),
        2,
        "6 小时后必须恢复允许一次刷新（累计 2）"
    );

    let rows = qa_audit_rows();
    assert_eq!(qa_count_outcome(&rows, "refreshed"), 2, "{rows:?}");
    assert_eq!(qa_count_outcome(&rows, "gateway_rejected"), 2, "{rows:?}");
    // 通知去重按真实 now_ms（不随时钟钩子走），两轮上锁都在真实时间几秒内 → 只有 1 条。
    let entries = qa_notifications();
    assert_eq!(qa_count_gateway_notes(&entries), 1, "{entries:?}");

    api_task.abort();
    refresh_task.abort();
    println!("B: at_33m=1 at_6h_plus_1s=2 refreshed_rows=2 gateway_rejected_rows=2 notes=1");
}

// ---------------------------------------------------------------------------
// C：跨进程（真子进程）
// ---------------------------------------------------------------------------

/// 见 `qa_child_round_body`：正常跑套件时是空用例，只被子进程模式激活。
#[test]
fn qa_brake_child_round() {
    qa_child_round_body();
}

#[tokio::test]
async fn qa_brake_c_gate_is_shared_across_processes() {
    let _env = crate::modules::TEST_ENV_LOCK.lock().await;
    let sandbox = QaFixedHome::new();
    let account_id = "qa-brake-c";
    crate::modules::account::save_accounts(&[qa_account(
        account_id,
        27 * 24 * QA_HOUR_MS,
        QA_HOUR_MS,
    )])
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

    let exe = qa_current_exe();
    let child_name = {
        let exe = exe.clone();
        qa_blocking(move || qa_resolve_child_test_name(&exe)).await
    };

    for round in 1..=4usize {
        let (exe, child, home) = (exe.clone(), child_name.clone(), sandbox.root.clone());
        let (refresh_url, api_base, account) = (
            refresh_url.clone(),
            api_base.clone(),
            account_id.to_string(),
        );
        let result = qa_blocking(move || {
            qa_run_child_round(
                &exe,
                &child,
                &home,
                &refresh_url,
                &api_base,
                &account,
                round,
            )
        })
        .await;
        assert_eq!(
            result["code"],
            json!(401),
            "第 {round} 轮子进程必须真的收到 401：{result}"
        );
    }
    assert!(
        api_hits.load(Ordering::SeqCst) >= 4,
        "业务桩只收到 {} 次请求，少于 4 轮",
        api_hits.load(Ordering::SeqCst)
    );
    assert_eq!(
        refresh_hits.load(Ordering::SeqCst),
        1,
        "4 个独立进程各遇一次 401，只允许 1 次刷新（闸门必须落盘共享）"
    );
    assert_eq!(qa_count_outcome(&qa_audit_rows(), "refreshed"), 1);

    // 闸门到期后（把盘上 until 前挪 7 小时）第 5 个进程必须恢复刷新。
    let aged = qa_age_gate(7);
    assert!(aged >= 1, "闸门文件里应有该账号：{aged}");
    let result = {
        let (exe, child, home) = (exe.clone(), child_name.clone(), sandbox.root.clone());
        let (refresh_url, api_base, account) = (
            refresh_url.clone(),
            api_base.clone(),
            account_id.to_string(),
        );
        qa_blocking(move || {
            qa_run_child_round(&exe, &child, &home, &refresh_url, &api_base, &account, 5)
        })
        .await
    };
    assert_eq!(
        result["code"],
        json!(401),
        "第 5 轮同样必须收到 401：{result}"
    );
    assert_eq!(
        refresh_hits.load(Ordering::SeqCst),
        2,
        "闸门过期后必须恢复允许一次刷新（累计 2）"
    );

    api_task.abort();
    refresh_task.abort();
    println!(
        "C: 4 processes -> refresh_hits=1；aged 7h -> refresh_hits=2；api_hits={}",
        api_hits.load(Ordering::SeqCst)
    );
}

/// 把阻塞的子进程调用挪出运行时线程：`#[tokio::test]` 默认单线程运行时，桩就在该运行时上；
/// 直接 `Command::output()` 会阻塞运行时 → 子进程连桩时没人 accept，双等到超时。
async fn qa_blocking<T, F>(job: F) -> T
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(job)
        .await
        .expect("阻塞子任务 panic")
}
