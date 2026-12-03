    // 凭据缺失（`credentialKind` = `missing`）时不得发出请求。
    //
    // 症状：账号库里的 token 被删掉后，积分页两张账号卡都显示「服务端返回了网页而不是数据，
    // 可能是代理或网关拦截」。真因是 `build_auth_headers` 把空 token 兜底成 `Bearer `
    // 照样发请求，网关回 HTML 错误页，分类器只能判成 `GatewayHtml`。这组用例把
    // 「不发请求 + 文案可行动」钉住，并守住「有凭据的账号行为不变」的回归。
    //
    // 单独成文件：`tests/failure.rs` 已 446 行，再塞进来会逼近 500 行硬线。

    /// 判据边界：只认「有没有凭据」。
    #[test]
    fn missing_credential_message_only_trips_when_no_token_at_all() {
        // 连凭据都没有：给出可行动文案，且文案里不许出现「代理 / 网关」这种指错方向的说法。
        let message = missing_credential_message(&json!({"id": "acc-none"}))
            .expect("无任何凭据应判为缺失");
        assert_eq!(message, MISSING_CREDENTIAL_MESSAGE);
        assert!(message.contains("重新登录"), "必须给出下一步：{message}");
        assert!(!message.contains("代理"), "不得把用户引向代理：{message}");
        assert!(!message.contains("网关"), "不得把用户引向网关：{message}");

        // 空串 / 纯空白 / 非字符串（如加密信封对象）都算「没有」。
        for account in [
            json!({"access_token": "", "refresh_token": ""}),
            json!({"access_token": "   "}),
            json!({"access_token": null}),
            json!({"access_token": {"$wbEncrypted": true, "envelope": "…"}}),
        ] {
            assert!(
                missing_credential_message(&account).is_some(),
                "空凭据应判为缺失：{account}"
            );
        }

        // 有 access token：不短路（过期与否交给 401 刷新链路判断）。
        assert!(missing_credential_message(&json!({"access_token": "AT"})).is_none());
        // 只有 refresh token：不短路，`ensure_fresh_token` 还有一次自愈机会。
        assert!(missing_credential_message(&json!({"refresh_token": "RT"})).is_none());
        // 两者都有：正常路径。
        assert!(
            missing_credential_message(&json!({"access_token": "AT", "refresh_token": "RT"}))
                .is_none()
        );
    }

    /// 积分查询入口：凭据缺失时**一个请求都不发**，并给出可行动文案。
    ///
    /// 断言「没发出请求」的口径：把域名覆盖到本地 stub 并让 stub 记录每一次请求
    /// （`spawn_credits_stub_server`），若链路真的发了请求就会被记下来 —— 计数为 0
    /// 才是「没发」，只断言文案无法区分「先发请求失败再兜底」。
    #[tokio::test]
    async fn credit_query_without_credentials_sends_no_request() {
        let _env = crate::modules::TEST_ENV_LOCK.lock().await;
        let _sandbox = CreditsSandboxHome::new();
        let account = json!({
            "id": "acc-credits-no-token", "uid": "uid-credits-no-token",
            "variant": "cn", "nickname": "凭据被删的账号",
        });
        crate::modules::account::save_accounts(std::slice::from_ref(&account))
            .expect("写入沙箱账号库");

        let (base_url, recorded, handle) = spawn_credits_stub_server(6, |_, _| {
            (
                200,
                json!({"code": 0, "data": {"Accounts": [{"PackageCode": "unexpected"}]}}),
            )
        })
        .await;
        let _base_guard = CreditsApiBaseGuard::set("acc-credits-no-token", base_url);
        let result = get_credit_expiry(&account).await;
        handle.abort();

        assert_eq!(result["ok"], false);
        assert_eq!(result["accountId"], "acc-credits-no-token");
        let error = result["error"].as_str().expect("error 应为字符串");
        assert_eq!(error, MISSING_CREDENTIAL_MESSAGE);
        assert!(!error.contains("代理"), "不得把用户引向代理：{error}");
        assert!(!error.contains("网页"), "不得再报「返回了网页」：{error}");
        // 本地判定，不伪造上游分类字段（伪造 `gateway_html` 正是本次要修的错误方向）。
        assert!(result.get("failureKind").is_none(), "不写上游档位：{result}");
        assert!(result.get("httpStatus").is_none(), "不写 HTTP 状态：{result}");

        let calls = crate::modules::locks::recover(&recorded).clone();
        assert!(
            calls.is_empty(),
            "凭据缺失时不得发出任何请求：{calls:?}"
        );
    }

    /// 请求出口（`send_req`）的兜底：即便调用方绕过积分查询入口直接发请求，
    /// 也不会带着空 `Bearer` 出去；返回形状与信封短路逐字段一致。
    #[tokio::test]
    async fn authenticated_post_without_credentials_short_circuits_at_send_req() {
        let _env = crate::modules::TEST_ENV_LOCK.lock().await;
        let _sandbox = CreditsSandboxHome::new();
        let account = json!({"id": "acc-bare", "uid": "uid-bare", "variant": "cn"});

        let (base_url, recorded, handle) =
            spawn_credits_stub_server(6, |_, _| (200, json!({"code": 0, "data": {}}))).await;
        let resp = authenticated_post(&account, &format!("{base_url}/probe"), json!({})).await;
        handle.abort();

        assert_eq!(resp["code"], -2);
        assert_eq!(resp["message"], MISSING_CREDENTIAL_MESSAGE);
        assert!(resp.get("failureKind").is_none());
        let calls = crate::modules::locks::recover(&recorded).clone();
        assert!(calls.is_empty(), "不得发出任何请求：{calls:?}");
    }

    /// 回归对照：有凭据的账号行为与改造前一致（正常发一次请求、正常解析积分）。
    #[tokio::test]
    async fn credit_query_with_token_still_calls_endpoint_once() {
        let _env = crate::modules::TEST_ENV_LOCK.lock().await;
        let _sandbox = CreditsSandboxHome::new();
        let now = now_ms();
        let account = json!({
            "id": "acc-credits-with-token", "uid": "uid-credits-with-token", "variant": "ai",
            "access_token": "AT-AI", "refresh_token": "RT-AI",
            "expiresAt": now + 48 * 3600 * 1000, "refreshedAt": now - 100_000,
        });
        crate::modules::account::save_accounts(std::slice::from_ref(&account))
            .expect("写入沙箱账号库");

        let deduction_end = now + 30 * 24 * 3600 * 1000;
        let (base_url, recorded, handle) = spawn_credits_stub_server(4, move |_, _| {
            (
                200,
                json!({
                    "code": 0,
                    "data": {"Accounts": [{
                        "PackageCode": "TCACA_code_007_nzdH5h4Nl0",
                        "PackageName": "活动赠送包",
                        "CycleCapacitySizePrecise": "10",
                        "CycleCapacityRemainPrecise": "7",
                        "DeductionEndTime": deduction_end,
                        "Status": 0,
                    }]},
                }),
            )
        })
        .await;
        let _base_guard = CreditsApiBaseGuard::set("acc-credits-with-token", base_url);
        let result = get_credit_expiry(&account).await;
        handle.abort();

        assert_eq!(result["ok"], true, "有凭据的账号不得被前置判定拦住：{result}");
        assert_eq!(result["totalRemaining"], 7.0);
        let calls = crate::modules::locks::recover(&recorded).clone();
        assert_eq!(calls.len(), 1, "国际版单接口只发一次：{calls:?}");
        assert_eq!(calls[0].auth.as_deref(), Some("Bearer AT-AI"));
    }
