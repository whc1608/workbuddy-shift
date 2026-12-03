    // 凭据缺失（账号库里连一个 token 都没有）时不得发出旅行请求。
    //
    // 症状：账号库里的 token 被删掉后，领奖 / 派发都显示「服务端返回了网页而不是数据，
    // 可能是代理或网关拦截」。真因是 `build_travel_headers` → `build_auth_headers` 把空
    // token 兜底成空 `Bearer ` 照样发请求，网关回整页 HTML，分类器只能判成 `GatewayHtml`。
    // 这组用例把「不发请求 + 文案可行动」钉住，并守住「有凭据的账号行为不变」的回归。
    //
    // 「没发出请求」的断言口径：把旅行域名覆盖到本地 stub（`TRAVEL_ENDPOINT_OVERRIDE`
    // + `spawn_travel_stub`），stub 记录每一次进站调用 —— 计数为 0 才是「没发」。
    //
    // 单独成文件：`tests/cycle.rs` 已 495 行，再塞进来就撞 500 行硬线。

    /// 文案边界：必须给出下一步（重新登录），不得把用户引向代理 / 网关。
    #[test]
    fn travel_missing_credential_message_is_actionable() {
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

    /// 派发 + 领奖：无凭据时**一个请求都不发**，两个入口给出同一句可行动文案。
    ///
    /// 两条入口共用 `travel_request_with_account` 出口，这里一并钉住：短路放在出口，
    /// 而不是各个业务函数里 —— 逐个改必然漏掉一条，漏掉的那条就是用户看到的「网关拦截」。
    #[tokio::test]
    async fn travel_depart_and_claim_without_credentials_send_no_request() {
        let _env = crate::modules::TEST_ENV_LOCK.lock().await;
        let sb = SandboxHome::new();
        let account = json!({
            "id": "acc-travel-no-token", "uid": "uid-travel-no-token", "variant": "cn",
            "credentialKind": "missing",
        });
        account::save_accounts(std::slice::from_ref(&account)).expect("写入沙箱账号库");
        let (ep, log, srv) = spawn_travel_stub(|_, _, _, _| {
            (
                200,
                json!({"code": 0, "data": {"state": "idle", "reward_credit": 9}}),
            )
        })
        .await;
        sb.set_endpoint("acc-travel-no-token", ep);

        let depart = depart_travel(account.clone(), &json!(3)).await.0;
        let claim = claim_travel(account, 77).await.0;
        srv.abort();

        for (label, result) in [("depart", &depart), ("claim", &claim)] {
            assert_eq!(result["ok"], false, "{label} 不得伪造成成功：{result}");
            assert_eq!(result["code"], -2, "{label} 沿用既有错误码：{result}");
            let message = result["message"].as_str().expect("message 应为字符串");
            assert_eq!(message, MISSING_CREDENTIAL_MESSAGE, "{label}");
            assert!(message.contains("重新登录"), "{label} 必须给出下一步：{message}");
            // 本地判定，不伪造上游分类字段。
            assert!(
                result.get("failureKind").is_none(),
                "{label} 不写上游档位：{result}"
            );
            assert!(
                result.get("httpStatus").is_none(),
                "{label} 不写 HTTP 状态：{result}"
            );
        }

        let calls = crate::modules::locks::recover(&log).clone();
        assert!(calls.is_empty(), "凭据缺失时不得发出任何请求：{calls:?}");
    }

    /// 状态查询同样在出口短路：不只是写操作（避免「只看旅行页也报网关拦截」）。
    #[tokio::test]
    async fn travel_status_without_credentials_sends_no_request() {
        let _env = crate::modules::TEST_ENV_LOCK.lock().await;
        let sb = SandboxHome::new();
        let account = json!({
            "id": "acc-travel-status-no-token", "uid": "uid-travel-status-no-token",
            "variant": "cn",
        });
        account::save_accounts(std::slice::from_ref(&account)).expect("写入沙箱账号库");
        let (ep, log, srv) = spawn_travel_stub(|_, _, _, _| {
            (
                200,
                json!({"code": 0, "data": {"state": "arrived", "record_id": 1}}),
            )
        })
        .await;
        sb.set_endpoint("acc-travel-status-no-token", ep);

        let (result, _account) = fetch_travel_status(account).await;
        srv.abort();

        assert_eq!(result["ok"], false, "无凭据不得报成 arrived：{result}");
        assert!(result.get("state").is_none(), "{result}");
        let error = result["error"].as_str().expect("error 应为字符串");
        assert_eq!(error, MISSING_CREDENTIAL_MESSAGE);
        let calls = crate::modules::locks::recover(&log).clone();
        assert!(calls.is_empty(), "凭据缺失时不得发出任何请求：{calls:?}");
    }

    /// 回归对照：有凭据的账号照常发一次请求、走既有成功路径。
    #[tokio::test]
    async fn travel_request_with_credentials_still_calls_endpoint_once() {
        let _env = crate::modules::TEST_ENV_LOCK.lock().await;
        let sb = SandboxHome::new();
        let now = now_ms();
        let account = json!({
            "id": "acc-travel-with-token", "uid": "uid-travel-with-token", "variant": "cn",
            "access_token": "AT-TR", "refresh_token": "RT-TR",
            "expiresAt": now + 48 * 3600 * 1000, "refreshedAt": now - 100_000,
        });
        account::save_accounts(std::slice::from_ref(&account)).expect("写入沙箱账号库");
        let (ep, log, srv) = spawn_travel_stub(|_, _, _, _| {
            (
                200,
                json!({"code": 0, "data": {"state": "idle", "daily_limit_reached": false}}),
            )
        })
        .await;
        sb.set_endpoint("acc-travel-with-token", ep);

        let resp =
            travel_request("/activity/growth/buddy/travel/status", "GET", None, &account).await;
        srv.abort();

        assert_eq!(resp["code"], 0, "有凭据的账号不得被前置判定拦住：{resp}");
        assert_eq!(resp["data"]["state"], "idle");
        let calls = crate::modules::locks::recover(&log).clone();
        assert_eq!(calls.len(), 1, "成功路径只发一次：{calls:?}");
        assert_eq!(calls[0].2, "Bearer AT-TR", "仍要带真凭据：{calls:?}");
    }
