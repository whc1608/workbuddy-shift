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
async fn travel_three_consecutive_401s_force_only_one_refresh() {
    let _env = crate::modules::TEST_ENV_LOCK.lock().await;
    let sandbox = SandboxHome::new();
    let now = now_ms();
    let account_id = "acc-travel-401-throttle";
    let account = json!({
        "id": account_id,
        "uid": "uid-travel-401-throttle",
        "variant": "cn",
        "access_token": uuid::Uuid::new_v4().to_string(),
        "refresh_token": uuid::Uuid::new_v4().to_string(),
        "expiresAt": now + 48 * 3600 * 1000,
        "refreshedAt": now - 1_000,
    });
    crate::modules::account::save_accounts(std::slice::from_ref(&account))
        .expect("save account");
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
    let (travel_url, calls, travel_server) =
        spawn_travel_stub(|_, _, _, _| (401, json!({"code": 401, "message": "unauthorized"})))
            .await;
    sandbox.set_endpoint(account_id, travel_url);
    let refresh_calls_before =
        crate::modules::refresh::REFRESH_HTTP_CALLS.load(std::sync::atomic::Ordering::SeqCst);

    for _ in 0..3 {
        let result = travel_request(
            "/activity/growth/buddy/travel/status",
            "GET",
            None,
            &account,
        )
        .await;
        assert_eq!(result["code"], 401);
    }
    travel_server.abort();
    refresh_server.await.expect("refresh stub finished");

    let refresh_calls_after =
        crate::modules::refresh::REFRESH_HTTP_CALLS.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(refresh_calls_after - refresh_calls_before, 1);
    assert_eq!(crate::modules::locks::recover(&calls).len(), 4);
    let log = std::fs::read_to_string(crate::modules::error_log::error_log_path())
        .expect("读取沙箱请求阶段日志");
    assert_eq!(log.matches("source=travel hop=status http_status=401").count(), 4);
    println!("travel: three consecutive 401s, forced_refresh_requests=1, status_401_hops=4");
}

#[tokio::test]
async fn travel_does_not_retry_request_after_revoked_refresh() {
    let _env = crate::modules::TEST_ENV_LOCK.lock().await;
    let sandbox = SandboxHome::new();
    let now = now_ms();
    let account_id = "acc-travel-revoked-401";
    let account = json!({
        "id": account_id,
        "uid": "uid-travel-revoked-401",
        "variant": "cn",
        "access_token": uuid::Uuid::new_v4().to_string(),
        "refresh_token": uuid::Uuid::new_v4().to_string(),
        "expiresAt": now + 48 * 3600 * 1000,
        "refreshedAt": now - 1_000,
    });
    crate::modules::account::save_accounts(std::slice::from_ref(&account))
        .expect("save account");
    let (refresh_url, refresh_server) = spawn_single_refresh_stub(
        401,
        json!({"code": 12153, "message": "invalid_grant"}),
    )
    .await;
    let _refresh_url =
        crate::modules::refresh::RefreshUrlOverrideForTest::set(account_id, refresh_url);
    let (travel_url, calls, travel_server) =
        spawn_travel_stub(|_, _, _, _| (401, json!({"code": 401, "message": "unauthorized"})))
            .await;
    sandbox.set_endpoint(account_id, travel_url);
    let refresh_calls_before =
        crate::modules::refresh::REFRESH_HTTP_CALLS.load(std::sync::atomic::Ordering::SeqCst);

    let result = travel_request(
        "/activity/growth/buddy/travel/status",
        "GET",
        None,
        &account,
    )
    .await;
    travel_server.abort();
    refresh_server.await.expect("refresh stub finished");

    assert_eq!(result["code"], 401);
    assert_eq!(
        crate::modules::locks::recover(&calls).len(),
        1,
        "revoked refresh must not retry the travel request"
    );
    let refresh_calls_after =
        crate::modules::refresh::REFRESH_HTTP_CALLS.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(refresh_calls_after - refresh_calls_before, 1);
}
