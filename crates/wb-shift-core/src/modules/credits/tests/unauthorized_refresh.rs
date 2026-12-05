async fn spawn_single_refresh_stub(
    status: u16,
    payload: Value,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind refresh stub");
    let address = listener.local_addr().expect("refresh stub address");
    let handle = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut request = Vec::new();
        let mut chunk = [0u8; 1024];
        let header_end = loop {
            let count = socket.read(&mut chunk).await.unwrap_or(0);
            if count == 0 {
                return;
            }
            request.extend_from_slice(&chunk[..count]);
            if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                break end + 4;
            }
        };
        let headers = String::from_utf8_lossy(&request[..header_end]);
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        while request.len() < header_end + content_length {
            let count = socket.read(&mut chunk).await.unwrap_or(0);
            if count == 0 {
                return;
            }
            request.extend_from_slice(&chunk[..count]);
        }
        let payload = payload.to_string();
        let reason = if status == 200 { "OK" } else { "Unauthorized" };
        let response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.shutdown().await;
    });
    (format!("http://{address}/v2/plugin/auth/token/refresh"), handle)
}

#[tokio::test]
async fn credits_three_consecutive_401s_force_only_one_refresh() {
    let _env = crate::modules::TEST_ENV_LOCK.lock().await;
    let _sandbox = CreditsSandboxHome::new();
    let now = now_ms();
    let account_id = "acc-credits-401-throttle";
    let account = json!({
        "id": account_id,
        "uid": "uid-credits-401-throttle",
        "variant": "cn",
        "access_token": uuid::Uuid::new_v4().to_string(),
        "refresh_token": uuid::Uuid::new_v4().to_string(),
        "expiresAt": now + 48 * 3600 * 1000,
        "refreshedAt": now - 1_000,
    });
    crate::modules::account::save_accounts(std::slice::from_ref(&account))
        .expect("写入沙箱账号库");
    let (refresh_url, refresh_server) = spawn_single_refresh_stub(
        200,
        json!({
            "code": 0,
            "data": {
                "accessToken": uuid::Uuid::new_v4().to_string(),
                "refreshToken": uuid::Uuid::new_v4().to_string(),
                "expiresIn": 172800,
                "refreshExpiresIn": 172800,
            }
        }),
    )
    .await;
    let _refresh_url =
        crate::modules::refresh::RefreshUrlOverrideForTest::set(account_id, refresh_url);
    let (base, recorded, api_server) = spawn_credits_stub_server(4, |_, _| {
        (401, json!({"code": 401, "message": "unauthorized"}))
    })
    .await;
    let _base_override = CreditsApiBaseGuard::set(account_id, base.clone());
    let refresh_calls_before =
        crate::modules::refresh::REFRESH_HTTP_CALLS.load(std::sync::atomic::Ordering::SeqCst);

    for _ in 0..3 {
        let (response, _) = authenticated_post_with_account(
            account.clone(),
            &format!("{base}/billing/meter/get-user-resource-summary"),
            json!({}),
        )
        .await;
        assert_eq!(response["code"], 401);
    }
    api_server.abort();
    refresh_server.await.expect("refresh stub finished");

    let refresh_calls_after =
        crate::modules::refresh::REFRESH_HTTP_CALLS.load(std::sync::atomic::Ordering::SeqCst);
    let audit_path = crate::modules::config::store_dir()
        .join(crate::modules::refresh_audit::REFRESH_AUDIT_FILE_NAME);
    let audit = std::fs::read_to_string(audit_path).expect("读取刷新审计");
    assert_eq!(
        refresh_calls_after - refresh_calls_before,
        1,
        "refresh calls should be throttled for one account: {audit}"
    );
    assert_eq!(crate::modules::locks::recover(&recorded).len(), 4);
    let log = std::fs::read_to_string(crate::modules::error_log::error_log_path())
        .expect("读取沙箱请求阶段日志");
    assert_eq!(log.matches("source=credits hop=summary http_status=401").count(), 4);
    println!("credits: three consecutive 401s, forced_refresh_requests=1, summary_401_hops=4");
}

#[test]
fn gateway_html_401_does_not_authorize_a_refresh() {
    let gateway = json!({"code": 401, "httpStatus": 401, "failureKind": "gateway_html"});
    let login = json!({"code": 401, "httpStatus": 401, "failureKind": "login_expired"});
    assert!(!is_unauthorized(&gateway), "网关页面的 HTTP 401 不应触发令牌轮换");
    assert!(is_unauthorized(&login));
}

#[tokio::test]
async fn credits_does_not_retry_request_after_revoked_refresh() {
    let _env = crate::modules::TEST_ENV_LOCK.lock().await;
    let _sandbox = CreditsSandboxHome::new();
    let now = now_ms();
    let account_id = "acc-credits-revoked-401";
    let account = json!({
        "id": account_id,
        "uid": "uid-credits-revoked-401",
        "variant": "cn",
        "access_token": uuid::Uuid::new_v4().to_string(),
        "refresh_token": uuid::Uuid::new_v4().to_string(),
        "expiresAt": now + 48 * 3600 * 1000,
        "refreshedAt": now - 1_000,
    });
    crate::modules::account::save_accounts(std::slice::from_ref(&account))
        .expect("写入沙箱账号库");
    let (refresh_url, refresh_server) = spawn_single_refresh_stub(
        401,
        json!({"code": 12153, "message": "invalid_grant"}),
    )
    .await;
    let _refresh_url =
        crate::modules::refresh::RefreshUrlOverrideForTest::set(account_id, refresh_url);
    let (base, recorded, api_server) = spawn_credits_stub_server(1, |_, _| {
        (401, json!({"code": 401, "message": "unauthorized"}))
    })
    .await;
    let _base_override = CreditsApiBaseGuard::set(account_id, base.clone());
    let refresh_calls_before =
        crate::modules::refresh::REFRESH_HTTP_CALLS.load(std::sync::atomic::Ordering::SeqCst);

    let (response, refreshed) = authenticated_post_with_account(
        account,
        &format!("{base}/billing/meter/test"),
        json!({}),
    )
    .await;
    api_server.abort();
    refresh_server.await.expect("refresh stub finished");

    assert_eq!(response["code"], 401);
    assert!(crate::modules::refresh::refresh_result_is_revoked(&refreshed));
    assert_eq!(crate::modules::locks::recover(&recorded).len(), 1);
    let refresh_calls_after =
        crate::modules::refresh::REFRESH_HTTP_CALLS.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(refresh_calls_after - refresh_calls_before, 1);
}
