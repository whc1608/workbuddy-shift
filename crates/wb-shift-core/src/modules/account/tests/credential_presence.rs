    // 共用判据 `has_any_credential` 的边界用例。
    //
    // 这条判据被 credits / checkin / travel 三个模块的「发请求之前短路」共用，边界一旦漂移
    // 就会出现「积分说有、旅行说没有」的分裂，所以单独成一组钉住它。

    /// 只认「有没有凭据」：空 / 空白 / null / 非字符串都算没有，任一 token 非空就算有。
    #[test]
    fn has_any_credential_only_looks_at_presence() {
        // 连凭据都没有。
        for account in [
            json!({"id": "acc-bare"}),
            json!({"id": "acc-empty", "access_token": "", "refresh_token": ""}),
            json!({"id": "acc-blank", "access_token": "   ", "refresh_token": "\t\n"}),
            json!({"id": "acc-null", "access_token": null, "refresh_token": null}),
            json!({"id": "acc-envelope", "access_token": {"$wbEncrypted": true, "envelope": "…"}}),
            json!({"id": "acc-number", "access_token": 12345}),
            // 非对象（账号库被外部改坏）：不 panic，按「没有」处理。
            json!("not-an-account"),
            Value::Null,
        ] {
            assert!(
                !has_any_credential(&account),
                "这些形态都应判为「没有凭据」：{account}"
            );
        }

        // 有 access_token：算有（过不过期不在本判据里判）。
        assert!(has_any_credential(&json!({"access_token": "AT"})));
        // 只有 refresh_token：也算有——还能刷新一次，说「没有凭据」是假话。
        assert!(has_any_credential(&json!({"refresh_token": "RT"})));
        assert!(has_any_credential(
            &json!({"access_token": "AT", "refresh_token": "RT"})
        ));
        // 一侧坏掉另一侧还在：仍然放行（信封 AT + 明文 RT 是 issue #94 的真实形态之一）。
        assert!(has_any_credential(&json!({
            "access_token": {"$wbEncrypted": true, "envelope": "…"},
            "refresh_token": "RT",
        })));
    }

    /// 过期不算「没有凭据」：过期是刷新路径的事，前置拦截会让账号永远自愈不了。
    ///
    /// 这条用例是判据边界的**反向约束**：将来有人顺手把 `expiresAt` 判断塞进
    /// `has_any_credential`，这里会立刻失败并指出原因。
    #[test]
    fn has_any_credential_ignores_expiry() {
        let now = crate::modules::config::now_ms();
        assert!(has_any_credential(&json!({
            "access_token": "AT",
            "refresh_token": "RT",
            "expiresAt": now - 3_600_000,
        })));
        assert!(has_any_credential(&json!({
            "access_token": "AT",
            "expiresAt": 0,
        })));
        // 反过来：没过期但没有 token，仍然是「没有凭据」。
        assert!(!has_any_credential(&json!({
            "expiresAt": now + 3_600_000,
        })));
    }
