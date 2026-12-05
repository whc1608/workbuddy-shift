// QA 独立验收：共享夹具（无用例，仅供 `qa_brake_acceptance.rs` / `qa_brake_boundaries.rs` 使用）。
//
// 由 `credits/mod.rs` 的 `#[cfg(test)] mod tests` 以 `include!` 引入，因此与本文件之外的
// 夹具（`failure.rs` 的 `CreditsSandboxHome` / `CreditsApiBaseGuard`）处于同一作用域。
// 所有名字都带 `qa_` 前缀，避免与工程师的用例/夹具重名。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};

pub(crate) const QA_CHILD_ENV: &str = "WB_QA_BRAKE_CHILD";
pub(crate) const QA_HOME_ENV: &str = "WB_QA_BRAKE_HOME";
pub(crate) const QA_REFRESH_ENV: &str = "WB_QA_BRAKE_REFRESH_URL";
pub(crate) const QA_API_ENV: &str = "WB_QA_BRAKE_API_BASE";
pub(crate) const QA_ACCOUNT_ENV: &str = "WB_QA_BRAKE_ACCOUNT";
pub(crate) const QA_CHILD_TEST_HINT: &str = "qa_brake_child_round";

pub(crate) const QA_HOUR_MS: i64 = 3600 * 1000;

/// 固定路径的沙箱家目录：子进程必须继承**同一个** `WB_SHIFT_HOME`，随机目录做不到。
pub(crate) struct QaFixedHome {
    pub(crate) root: PathBuf,
    previous: Option<std::ffi::OsString>,
}

impl QaFixedHome {
    pub(crate) fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "workbuddy-shift-qa-brake-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&root).expect("创建 QA 沙箱家目录");
        let previous = std::env::var_os(crate::modules::config::HOME_ENV_VAR);
        std::env::set_var(crate::modules::config::HOME_ENV_VAR, &root);
        Self { root, previous }
    }
}

impl Drop for QaFixedHome {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var(crate::modules::config::HOME_ENV_VAR, value),
            None => std::env::remove_var(crate::modules::config::HOME_ENV_VAR),
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// 无限接受连接的桩：固定状态码 + 固定响应体，每次请求计数 +1。
///
/// 不能用 `spawn_credits_stub_server(n, ..)`：它只接受 n 次，第 n+1 次连接的请求拿不到响应，
/// 会变成传输错误（`code == -1`，不再触发 401 刷新），把「断路器生效」误判成「桩用完了」。
pub(crate) async fn qa_stub(
    status: u16,
    body: Value,
    hits: Arc<AtomicUsize>,
) -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定 QA 桩端口");
    let address = listener.local_addr().expect("读取 QA 桩地址");
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let hits = Arc::clone(&hits);
            let body = body.clone();
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut chunk = [0u8; 1024];
                let header_end = loop {
                    let count = socket.read(&mut chunk).await.unwrap_or(0);
                    if count == 0 {
                        return;
                    }
                    request.extend_from_slice(&chunk[..count]);
                    if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        break end + 4;
                    }
                };
                let headers = String::from_utf8_lossy(&request[..header_end]).to_string();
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
                hits.fetch_add(1, Ordering::SeqCst);
                let payload = body.to_string();
                let reason = if status == 200 { "OK" } else { "Unauthorized" };
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (format!("http://{address}"), handle)
}

/// 刷新桩的成功响应。
///
/// `expiresIn` 必须远大于 `lazy_refresh_hours`（出厂 24h）：否则 `ensure_fresh_token`
/// 每轮都会按「临期」内联刷新（`stale = e - now < lazy_h * 3600_000`），于是每一轮都能
/// 绕开闸门各自刷一次，把「闸门没生效」误报成 P0。
pub(crate) fn qa_refresh_success() -> Value {
    json!({"code": 0, "data": {
        "accessToken": format!("qa-rotated-at-{}", uuid::Uuid::new_v4().simple()),
        "refreshToken": qa_jti_token(&format!("n{}", uuid::Uuid::new_v4().simple())),
        "expiresIn": 2_592_000,
        "refreshExpiresIn": 172800,
    }})
}

/// 造一个「形状像 JWT」的 refresh token：`e30.<payload>.<signature>`。
///
/// 只有这种形状才能被 `refresh_audit::jti_prefix` 解出 jti；纯随机串会让
/// `prevRtJti`/`newRtJti` 恒为 null，把「jti 只留 8 位」的断言变成永远为假。
pub(crate) fn qa_jti_token(jti: &str) -> String {
    use base64::Engine;
    let claims =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json!({"jti": jti}).to_string());
    format!("e30.{claims}.{}", uuid::Uuid::new_v4().simple())
}

pub(crate) fn qa_account(id: &str, expires_in_ms: i64, refreshed_age_ms: i64) -> Value {
    let now = now_ms();
    json!({
        "id": id,
        "uid": format!("{id}-uid"),
        "variant": "cn",
        "access_token": format!("qa-at-{}", uuid::Uuid::new_v4().simple()),
        "refresh_token": qa_jti_token("old00001-qa"),
        "expiresAt": now + expires_in_ms,
        "refreshedAt": now - refreshed_age_ms,
    })
}

pub(crate) fn qa_store() -> PathBuf {
    crate::modules::config::store_dir()
}

pub(crate) fn qa_gate_path() -> PathBuf {
    qa_store().join(crate::modules::refresh::GATEWAY_REJECTIONS_FILE_NAME)
}

pub(crate) fn qa_gate_read() -> std::collections::BTreeMap<String, i64> {
    match std::fs::read_to_string(qa_gate_path()) {
        Ok(text) => serde_json::from_str(&text).expect("闸门文件必须是 {id: until_ms}"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(error) => panic!("闸门文件不可读：{error}"),
    }
}

/// 直接改写闸门文件（模拟「另一个进程已上锁」或「6 小时已过去」）。
pub(crate) fn qa_gate_write(map: &std::collections::BTreeMap<String, i64>) {
    let path = qa_gate_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("创建 store 目录");
    }
    std::fs::write(&path, serde_json::to_string(map).expect("序列化闸门")).expect("写入闸门");
}

/// 把闸门里所有到期时刻往前挪 `hours` 小时（模拟「6 小时窗口已过」）。
pub(crate) fn qa_age_gate(hours: i64) -> usize {
    let mut map = qa_gate_read();
    for until in map.values_mut() {
        *until -= hours * QA_HOUR_MS;
    }
    let aged = map.len();
    qa_gate_write(&map);
    aged
}

pub(crate) fn qa_audit_rows() -> Vec<Value> {
    let path = qa_store().join(crate::modules::refresh_audit::REFRESH_AUDIT_FILE_NAME);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("审计行必须是合法 JSON"))
        .collect()
}

pub(crate) fn qa_notifications() -> Vec<crate::modules::notifications::NotificationEntry> {
    crate::modules::notifications::list_at(&qa_store()).expect("读取通知存档")
}

pub(crate) fn qa_count_outcome(rows: &[Value], outcome: &str) -> usize {
    rows.iter()
        .filter(|row| row["outcome"] == json!(outcome))
        .count()
}

pub(crate) fn qa_count_gateway_notes(
    entries: &[crate::modules::notifications::NotificationEntry],
) -> usize {
    entries
        .iter()
        .filter(|entry| {
            entry.title == crate::modules::notifications::GATEWAY_REJECTION_NOTIFICATION_TITLE
        })
        .count()
}

/// 打一次业务接口（桩会回 401），并返回 `(响应, 本轮账号快照)`。
pub(crate) async fn qa_round(account_id: &str, api_base: &str) -> (Value, Value) {
    let account = crate::modules::account::find_account(account_id)
        .expect("读回沙箱账号（父用例必须先写入）");
    authenticated_post_with_account(
        account,
        &format!("{api_base}/billing/meter/get-user-resource-summary"),
        json!({}),
    )
    .await
}

pub(crate) fn qa_current_exe() -> PathBuf {
    std::env::current_exe().expect("定位测试二进制")
}

/// 从 `--list` 输出反查子用例的**完整测试名**（不硬编码模块路径：过滤词与实际注册名
/// 错位正是上一轮验收报告翻车的根因）。
pub(crate) fn qa_resolve_child_test_name(exe: &Path) -> String {
    let output = std::process::Command::new(exe)
        .arg("--list")
        .output()
        .expect("运行测试二进制 --list");
    let stdout = String::from_utf8_lossy(&output.stdout);
    if let Some(name) = stdout
        .lines()
        .filter(|line| line.contains(QA_CHILD_TEST_HINT))
        .filter_map(|line| line.trim().strip_suffix(": test"))
        .map(str::trim)
        .find(|name| !name.is_empty())
    {
        return name.to_string();
    }
    let head: Vec<&str> = stdout.lines().take(5).collect();
    panic!("--list 里找不到含 {QA_CHILD_TEST_HINT} 的用例；输出前 5 行: {head:?}");
}

/// 跑一个子进程轮次；断言退出码 0，并返回它打印的 JSON 结果行。
#[allow(clippy::too_many_arguments)]
pub(crate) fn qa_run_child_round(
    exe: &Path,
    child_name: &str,
    home: &Path,
    refresh_url: &str,
    api_base: &str,
    account_id: &str,
    round: usize,
) -> Value {
    let output = std::process::Command::new(exe)
        .arg("--exact")
        .arg(child_name)
        .arg("--nocapture")
        .arg("--test-threads=1")
        .env(QA_CHILD_ENV, "1")
        .env(QA_HOME_ENV, home)
        .env(QA_REFRESH_ENV, refresh_url)
        .env(QA_API_ENV, api_base)
        .env(QA_ACCOUNT_ENV, account_id)
        .output()
        .expect("启动子进程轮次");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(
        output.status.success(),
        "第 {round} 轮子进程失败（child={child_name} status={:?}）\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
        output.status
    );
    stdout
        .lines()
        // 测试 harness 会给出 `test <name> ... {json}` 这种带前缀的行（`--nocapture`），
        // 所以从第一个 `{` 起截取，而不是要求整行是 JSON。
        .find_map(|line| {
            let start = line.find('{')?;
            serde_json::from_str::<Value>(&line[start..]).ok()
        })
        .filter(|value| value.get("qa_child").is_some())
        .unwrap_or_else(|| {
            panic!("第 {round} 轮子进程没有输出 qa_child 结果行（child={child_name}）：{stdout}")
        })
}

/// 子进程侧的一轮（正常 `cargo test` 里读不到开关会立即返回，等同于空用例）。
pub(crate) fn qa_child_round_body() {
    if std::env::var(QA_CHILD_ENV).is_err() {
        return;
    }
    let home = std::env::var(QA_HOME_ENV).expect("子进程缺 WB_QA_BRAKE_HOME");
    std::env::set_var(crate::modules::config::HOME_ENV_VAR, &home);
    let account_id = std::env::var(QA_ACCOUNT_ENV).expect("子进程缺账号 id");
    let refresh_url = std::env::var(QA_REFRESH_ENV).expect("子进程缺刷新桩地址");
    let api_base = std::env::var(QA_API_ENV).expect("子进程缺业务桩地址");
    let _refresh_override =
        crate::modules::refresh::RefreshUrlOverrideForTest::set(&account_id, refresh_url);
    let _api_override = CreditsApiBaseGuard::set(&account_id, api_base.clone());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("子进程 tokio 运行时");
    let code = runtime.block_on(async {
        let (response, _) = qa_round(&account_id, &api_base).await;
        response["code"].clone()
    });
    println!(
        "{}",
        json!({"qa_child": true, "code": code, "pid": std::process::id()})
    );
    // 显式退出：避免测试 harness 收尾时把沙箱目录删掉（父进程还要继续用）。
    std::process::exit(0);
}
