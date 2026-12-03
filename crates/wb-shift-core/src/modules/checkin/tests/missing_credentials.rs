    // 凭据缺失（账号库里连一个 token 都没有）时不得发出签到请求。
    //
    // 症状：账号库里的 token 被删掉后，签到期任务与「刷新并签到」都会显示
    // 「服务端返回了网页而不是数据，可能是代理或网关拦截」。真因是 `build_auth_headers`
    // 把空 token 兜底成空 `Bearer ` 照样发请求，网关回整页 HTML，分类器只能判成
    // `GatewayHtml`。这组用例把「不发请求 + 文案可行动」钉住，并守住「有凭据的账号
    // 行为不变」的回归。
    //
    // 「没发出请求」的断言口径：把签到域名覆盖到本地 stub（`CHECKIN_ENDPOINT_OVERRIDE`
    // + `spawn_checkin_stub`），stub 记录每一次进站调用。若链路真的发了请求就会被记下来 ——
    // 计数为 0 才是「没发」；只断言文案无法区分「先发请求失败再兜底」。
    //
    // 单独成文件：`tests/status.rs` 已 498 行，再塞进来就撞 500 行硬线。

    /// 文案边界：必须给出下一步（重新登录），不得把用户引向代理 / 网关。
    #[test]
    fn checkin_missing_credential_message_is_actionable() {
        assert!(
            MISSING_CREDENTIAL_MESSAGE.contains("重新登录"),
            "必须给出下一步：{MISSING_CREDENTIAL_MESSAGE}"
        );
        for wrong in ["代理", "网关", "网页"] {
            assert!(
                !MISSING_CREDENTIAL_MESSAGE.contains(wrong),
                "不得出现「{wrong}」这种指错方向的说法：{MISSING_CREDENTIAL_MESSAGE}"
            );
        }
    }

    /// 提交签到（`perform_checkin`）：无凭据时**一个请求都不发**。
    #[tokio::test]
    async fn perform_checkin_without_credentials_sends_no_request() {
        let _env = crate::modules::TEST_ENV_LOCK.lock().await;
        let _sb = SandboxHome::new();
        let account = json!({
            "id": "acc-checkin-no-token", "uid": "uid-checkin-no-token", "variant": "cn",
            "credentialKind": "missing",
        });
        crate::modules::account::save_accounts(std::slice::from_ref(&account)).expect("写入沙箱账号库");
        let (ep, log, srv) = spawn_checkin_stub(|_, _, _| {
            (
                200,
                json!({"code": 0, "data": {"today_checked_in": false}}),
            )
        })
        .await;
        *crate::modules::locks::recover(&CHECKIN_ENDPOINT_OVERRIDE) =
            Some(("acc-checkin-no-token".into(), ep));

        let result = perform_checkin(&account).await;
        srv.abort();

        assert_eq!(result["ok"], false, "无凭据不得伪造成成功：{result}");
        let error = result["error"].as_str().expect("error 应为字符串");
        assert_eq!(error, MISSING_CREDENTIAL_MESSAGE);
        assert!(error.contains("重新登录"), "必须给出下一步：{error}");
        // 本地判定，不伪造上游分类字段（伪造 `gateway_html` 正是本次要修的错误方向）。
        assert!(result.get("failureKind").is_none(), "不写上游档位：{result}");
        assert!(result.get("httpStatus").is_none(), "不写 HTTP 状态：{result}");

        let calls = crate::modules::locks::recover(&log).clone();
        assert!(calls.is_empty(), "凭据缺失时不得发出任何请求：{calls:?}");
    }

    /// 查询签到状态（`get_checkin_status`）：另一个入口，同样**一个请求都不发**。
    ///
    /// 两条入口分别覆盖：状态查询与提交走不同的 response → 结果映射，
    /// 只在其中一条加短路会漏掉另一条的「网关拦截」误报。
    #[tokio::test]
    async fn get_checkin_status_without_credentials_sends_no_request() {
        let _env = crate::modules::TEST_ENV_LOCK.lock().await;
        let _sb = SandboxHome::new();
        let account = json!({
            "id": "acc-checkin-status-no-token", "uid": "uid-checkin-status-no-token",
            "variant": "cn",
        });
        crate::modules::account::save_accounts(std::slice::from_ref(&account)).expect("写入沙箱账号库");
        let (ep, log, srv) = spawn_checkin_stub(|_, _, _| {
            (
                200,
                json!({"code": 0, "data": {"today_checked_in": true}}),
            )
        })
        .await;
        *crate::modules::locks::recover(&CHECKIN_ENDPOINT_OVERRIDE) =
            Some(("acc-checkin-status-no-token".into(), ep));

        let result = get_checkin_status(&account).await;
        srv.abort();

        assert_eq!(result["ok"], false, "无凭据不得报成已签到：{result}");
        assert!(result.get("todayCheckedIn").is_none(), "{result}");
        let error = result["error"].as_str().expect("error 应为字符串");
        assert_eq!(error, MISSING_CREDENTIAL_MESSAGE);
        let calls = crate::modules::locks::recover(&log).clone();
        assert!(calls.is_empty(), "凭据缺失时不得发出任何请求：{calls:?}");
    }

    /// 回归对照：有凭据的账号照常发一次请求、走既有成功路径。
    #[tokio::test]
    async fn perform_checkin_with_credentials_still_calls_endpoint_once() {
        let _env = crate::modules::TEST_ENV_LOCK.lock().await;
        let _sb = SandboxHome::new();
        let now = now_ms();
        let account = json!({
            "id": "acc-checkin-with-token", "uid": "uid-checkin-with-token", "variant": "cn",
            "access_token": "AT-CN", "refresh_token": "RT-CN",
            "expiresAt": now + 48 * 3600 * 1000, "refreshedAt": now - 100_000,
        });
        crate::modules::account::save_accounts(std::slice::from_ref(&account)).expect("写入沙箱账号库");
        let (ep, log, srv) = spawn_checkin_stub(|_, _, _| {
            (200, json!({"code": 0, "data": {"credit": 1}}))
        })
        .await;
        *crate::modules::locks::recover(&CHECKIN_ENDPOINT_OVERRIDE) =
            Some(("acc-checkin-with-token".into(), ep));

        let result = perform_checkin(&account).await;
        srv.abort();

        assert_eq!(result["ok"], true, "有凭据的账号不得被前置判定拦住：{result}");
        let calls = crate::modules::locks::recover(&log).clone();
        assert_eq!(calls.len(), 1, "签到成功路径只发一次：{calls:?}");
        assert_eq!(calls[0].1, "Bearer AT-CN", "仍要带真凭据：{calls:?}");
    }
