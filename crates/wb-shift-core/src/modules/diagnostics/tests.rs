//! 诊断包的行为测试：脱敏不泄漏、分段齐全、日志聚合、失败降级、并行探测。
//!
//! 全部用临时目录与手写事实，**不读真实数据目录**：只有
//! [`probe_store_writable`](super::report::probe_store_writable) 这类生产专用探测
//! 不在测试路径上。

use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use super::facts::{self, AccessState, AccountFact, ReloginState, TokenKind};
use super::report::{
    build_report, hook_state_from_status, probe_clients, save_report, ClientProbe, HookState,
    HookTarget, HostForm, ProbeSpec, ProbeStatus, ReportFacts, ReportInput, ReportSources,
    DEFAULT_LOG_LINES, MAX_REPORT_BYTES,
};
use super::{account_bucket, format_timestamp_with_offset, redact_text};

/// 临时目录 + `error.log` 路径。
fn temp_log(name: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "workbuddy-shift-diagnostics-{name}-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).expect("创建临时目录");
    let path = dir.join("error.log");
    (dir, path)
}

fn write_log(path: &Path, lines: &[serde_json::Value]) {
    let text = lines
        .iter()
        .map(|line| serde_json::to_string(line).expect("日志行可序列化"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(path, format!("{text}\n")).expect("写入临时日志");
}

fn input() -> ReportInput {
    ReportInput {
        host_form: HostForm::Desktop,
        locale: "zh-CN".to_string(),
        account_count: 2,
        clients: vec![
            ClientProbe::new("WorkBuddy", true, Some("5.11.3".to_string())),
            ClientProbe {
                name: "JetBrains 插件".to_string(),
                installed: false,
                version: None,
                running: None,
                probe_status: ProbeStatus::Timeout,
                elapsed_ms: Some(800),
            },
        ],
    }
}

/// 手动构造两条账号事实：一个明文、一个信封。
fn sample_account_facts(now: i64) -> Vec<AccountFact> {
    let accounts = vec![
        json!({
            "access_token": "PLAINTEXT-SECRET-TOKEN-abcdef",
            "refresh_token": "REFRESH-SECRET-abcdef",
            "expiresAt": now + 5 * 3_600_000i64,
            "credentialSource": "oauth",
            "variant": "cn",
            "email": "leak@example.com",
            "uid": "uid-123",
            "nickname": "私有昵称",
        }),
        json!({
            "access_token": {"$wbEncrypted": "ENVELOPE-BODY"},
            "variant": "cn",
            "credentialSource": "local",
        }),
    ];
    facts::account_facts(&accounts, now)
}

fn base_sources(log: PathBuf, facts: ReportFacts) -> ReportSources {
    ReportSources {
        error_log: log,
        error_log_limit: DEFAULT_LOG_LINES,
        hook: Some(HookState {
            installed: true,
            registered_targets: 1,
            total_targets: 2,
            script_exists: true,
            targets: vec![
                HookTarget {
                    label: "Claude CLI".to_string(),
                    exists: true,
                    installed: true,
                },
                HookTarget {
                    label: "CodeBuddy".to_string(),
                    exists: true,
                    installed: false,
                },
            ],
        }),
        store_writable: Some(true),
        generated_at_ms: 1_700_000_000_123,
        utc_offset_seconds: 8 * 3600,
        facts,
    }
}

#[test]
fn format_timestamp_uses_injected_offset() {
    // 2026-11-27 16:53:36 UTC = 2026-11-28 00:53:36 +08:00
    let ms = 1_795_798_416_000i64;
    assert_eq!(
        format_timestamp_with_offset(ms, 8 * 3600),
        "2026-11-28 00:53:36 +08:00"
    );
    // UTC 偏移 0。
    assert_eq!(
        format_timestamp_with_offset(ms, 0),
        "2026-11-27 16:53:36 +00:00"
    );
    // 负偏移。
    assert_eq!(
        format_timestamp_with_offset(ms, -5 * 3600),
        "2026-11-27 11:53:36 -05:00"
    );
}

/// 报告快照：分段齐全、账号只有 #1/#2、全文不含 token / 路径 / 邮箱样例子串。
#[test]
fn report_snapshot_has_sections_and_no_secrets() {
    let (dir, log) = temp_log("snapshot");
    write_log(
        &log,
        &[
            json!({"ts": 1_700_000_000_000i64, "kind": "backend", "message": "读取 /Users/alex/x.json 失败", "detail": "Authorization: Bearer sk-secret-123"}),
            json!({"ts": 1_700_000_000_100i64, "kind": "backend", "message": "切换失败", "detail": ""}),
            json!({"ts": 1_700_000_000_200i64, "kind": "backend", "message": "联系 leak@example.com", "detail": ""}),
        ],
    );
    let now = 1_700_000_000_123i64;
    let facts = ReportFacts {
        accounts: sample_account_facts(now),
        account_store: Some(facts::AccountStoreFact {
            total: 2,
            size_bytes: Some(1024),
            backups: 1,
        }),
        workbuddy: vec![facts::WorkBuddyFacts {
            variant: "国内版".to_string(),
            installed: true,
            running: true,
            version: Some("5.11.3".to_string()),
            auth_present: true,
            auth_parseable: true,
            auth_bytes: Some(2048),
            account_count: Some(1),
            token_kind: "信封".to_string(),
        }],
        ..Default::default()
    };
    let report = build_report(&input(), &base_sources(log, facts));

    for needle in [
        "[时间]",
        "[环境]",
        "[WorkBuddy]",
        "[账号]",
        "[凭据健康]",
        "[刷新与保活]",
        "[客户端]",
        "[限额 hook]",
        "[会话关联]",
        "[统计与自动化]",
        "[设置摘要]",
        "[凭据事件]",
        "[最近错误日志]",
        "[诊断生成]",
        "生成时间: 2023-11-15 06:13:20 +08:00",
        "#1 国内版",
        "#2 国内版",
        "token=明文",
        "token=信封",
        "探测超时（>800ms）",
        "已注册配置: 1/2 处",
        "5.11.3",
    ] {
        assert!(report.contains(needle), "报告缺少 {needle}：\n{report}");
    }
    // 头部含本地偏移。
    assert!(report.contains("+08:00"), "头部应含本地偏移：\n{report}");
    // 账号只以 #1/#2 出现，不出现身份。
    for secret in [
        "PLAINTEXT-SECRET-TOKEN-abcdef",
        "REFRESH-SECRET-abcdef",
        "ENVELOPE-BODY",
        "leak@example.com",
        "uid-123",
        "私有昵称",
        "/Users/alex/x.json",
        "sk-secret-123",
    ] {
        assert!(
            !report.contains(secret),
            "诊断包泄漏了 {secret}：\n{report}"
        );
    }
    // 正文里不应出现 "账号 #3" 之类。
    assert!(!report.contains("#3"));

    std::fs::remove_dir_all(&dir).expect("清理临时目录");
}

/// 分段顺序固定（便于 diff，也是与本项目 issue 模板对齐的契约）。
#[test]
fn sections_are_in_fixed_order() {
    const EXPECTED: [&str; 14] = [
        "[时间]",
        "[环境]",
        "[WorkBuddy]",
        "[账号]",
        "[客户端]",
        "[限额 hook]",
        "[会话关联]",
        "[统计与自动化]",
        "[设置摘要]",
        "[凭据事件]",
        "[凭据健康]",
        "[刷新与保活]",
        "[最近错误日志]",
        "[诊断生成]",
    ];
    let (dir, log) = temp_log("order");
    write_log(&log, &[]);
    let report = build_report(&input(), &base_sources(log, ReportFacts::default()));
    let mut cursor = 0usize;
    for section in EXPECTED {
        let found = report[cursor..].find(section).unwrap_or_else(|| {
            panic!("分段顺序错误：找不到 {section}（从 {cursor} 起）\n{report}")
        });
        cursor += found + section.len();
    }
    std::fs::remove_dir_all(&dir).expect("清理临时目录");
}

/// 日志按 (kind,message) 聚合：重复项计一次并带 count。
#[test]
fn error_log_is_aggregated_with_count() {
    let (dir, log) = temp_log("aggregate");
    write_log(
        &log,
        &[
            json!({"ts": 1_700_000_000_000i64, "kind": "backend", "message": "更新超时", "detail": "a"}),
            json!({"ts": 1_700_000_000_100i64, "kind": "backend", "message": "更新超时", "detail": "b"}),
            json!({"ts": 1_700_000_000_200i64, "kind": "backend", "message": "更新超时", "detail": "c"}),
            json!({"ts": 1_700_000_000_300i64, "kind": "frontend_crash", "message": "渲染崩溃", "detail": ""}),
        ],
    );
    let report = build_report(&input(), &base_sources(log, ReportFacts::default()));
    assert!(
        report.contains("更新超时") && report.contains("×3"),
        "重复日志应聚合计数：\n{report}"
    );
    // 另一条不同 (kind,message) 不计数。
    assert!(report.contains("渲染崩溃"), "\n{report}");
    std::fs::remove_dir_all(&dir).expect("清理临时目录");
}

/// 非 JSON 日志行（旧版本直接写纯文本）仍要出现在报告里，且被脱敏；
/// 不允许出现「kind=backend、message 为空」的空壳行。
#[test]
fn raw_log_lines_stay_visible_and_masked() {
    let (dir, log) = temp_log("raw");
    std::fs::write(
        &log,
        "\"panic at C:/Users/alex/app.log\"\nnot json at /home/alex/x\n",
    )
    .expect("写入临时日志");
    let report = build_report(&input(), &base_sources(log, ReportFacts::default()));
    assert!(report.contains("[raw]"), "原生行应单独成组：\n{report}");
    assert!(report.contains("panic at"), "\n{report}");
    assert!(
        !report.contains("C:/Users/alex"),
        "路径应被脱敏：\n{report}"
    );
    assert!(!report.contains("/home/alex"), "路径应被脱敏：\n{report}");
    // 不应出现空的 backend 行（旧实现的 bug）。
    assert!(
        !report
            .lines()
            .any(|line| line.trim() == "[backend]  时间未知"),
        "出现了空壳日志行：\n{report}"
    );
    std::fs::remove_dir_all(&dir).expect("清理临时目录");
}

/// 日志窗口固定在最近 [`DEFAULT_LOG_LINES`] 条（更早的丢弃）。
#[test]
fn error_log_window_keeps_last_fifty_lines() {
    let (dir, log) = temp_log("window");
    let lines: Vec<serde_json::Value> = (0..60)
        .map(|i| {
            json!({
                "ts": 1_700_000_000_000i64 + i * 1_000,
                "kind": "backend",
                "message": format!("事件-{i:02}"),
                "detail": "",
            })
        })
        .collect();
    write_log(&log, &lines);
    let report = build_report(&input(), &base_sources(log, ReportFacts::default()));
    // 最近 50 条 = 事件-10 .. 事件-59；更早的 0..9 必须被丢掉。
    assert!(report.contains("事件-59"), "\n{report}");
    assert!(report.contains("事件-10"), "\n{report}");
    assert!(
        !report.contains("事件-09"),
        "超出窗口的日志不应出现：\n{report}"
    );
    assert!(
        report.contains("回看: 最近 50 条"),
        "应写明回看条数：\n{report}"
    );
    std::fs::remove_dir_all(&dir).expect("清理临时目录");
}

/// 报告超过 4 MiB 上限时省略日志段并注明，绝不返回超限内容。
#[test]
fn oversized_report_drops_log_section_with_note() {
    let (dir, log) = temp_log("oversize");
    let huge = "x".repeat(MAX_REPORT_BYTES + 1024);
    write_log(
        &log,
        &[
            json!({"ts": 1_700_000_000_000i64, "kind": "backend", "message": "巨型日志", "detail": huge}),
        ],
    );
    let report = build_report(&input(), &base_sources(log, ReportFacts::default()));
    assert!(
        report.len() <= MAX_REPORT_BYTES,
        "报告 {} 字节超过上限 {}",
        report.len(),
        MAX_REPORT_BYTES
    );
    assert!(
        report.contains("本段整体省略"),
        "应注明日志段被截断：\n{}",
        &report[..report.len().min(2000)]
    );
    assert!(!report.contains("巨型日志"), "超限日志不应出现");
    std::fs::remove_dir_all(&dir).expect("清理临时目录");
}

/// 读不到日志 / 读不到 hook / 未探测目录时也要出完整报告，只写降级说明。
#[test]
fn report_survives_missing_inputs() {
    let report = build_report(
        &ReportInput::new(HostForm::WebUi, "en-US", 0),
        &ReportSources {
            error_log: std::env::temp_dir().join("workbuddy-shift-does-not-exist.log"),
            error_log_limit: DEFAULT_LOG_LINES,
            hook: None,
            store_writable: None,
            generated_at_ms: 0,
            utc_offset_seconds: 0,
            facts: ReportFacts::default(),
        },
    );
    assert!(report.contains("（没有日志文件，或读不出来）"));
    assert!(report.contains("状态: 读取失败"));
    assert!(report.contains("未探测"));
    assert!(report.contains("（未提供探测结果）"));
    assert!(report.contains("宿主标识: webui"));
    assert!(report.contains("账号数量: 0 个"));
    assert!(report.contains("credential: 未配置"));
    assert!(report.contains("会话关联") && report.contains("无记录"));
}

/// hook 状态投影：只保留标签 / 布尔 / 计数。
#[test]
fn hook_state_projection_counts_targets() {
    let status = json!({
        "installed": true,
        "scriptExists": true,
        "targets": [
            {"label": "A", "path": "/secret/a", "exists": true, "installed": true},
            {"label": "B", "path": "/secret/b", "exists": false, "installed": false},
        ]
    });
    let hook = hook_state_from_status(&status).expect("some");
    assert!(hook.installed);
    assert!(hook.script_exists);
    assert_eq!(hook.total_targets, 2);
    assert_eq!(hook.registered_targets, 1);
    assert_eq!(hook.targets[0].label, "A");
}

/// 并行探测的第一条：三个**快**探针（正常 / panic / 正常），只断言「顺序稳定」与
/// `Ok` / `Error` 的归类，**不断言任何时间上界**。
///
/// 与下面的 `probe_clients_times_out_on_stuck_probe` 拆成两个用例是有原因的，别再合并：
/// 原来这里用 `timeout_ms = 80` 同时测「快探针能跑完」和「慢探针会超时」，但
/// `cargo test` 并发跑上千用例时 80ms 并不足以保证 fast 线程被调度并 send 回来，
/// 偶发把 `Ok` 判成 `Timeout`（R8-T5 的 flake）。顺序与状态是确定结论，耗时不是，
/// 所以阈值放到 5000ms（只防死锁，不当断言），时间相关断言全部搬到超时用例里。
#[test]
fn probe_clients_keeps_order_and_status() {
    let specs = vec![
        ProbeSpec::new("fast", || json!({"installed": true, "version": "1.0.0"})),
        ProbeSpec::new("boom", || panic!("probe exploded")),
        ProbeSpec::new("second", || json!({"installed": false})),
    ];
    let probes = probe_clients(specs, 5000);
    assert_eq!(probes.len(), 3);
    // 顺序与传入顺序一致（先全部 spawn、再按序 recv，因此稳定可断言）。
    assert_eq!(probes[0].name, "fast");
    assert_eq!(probes[1].name, "boom");
    assert_eq!(probes[2].name, "second");
    // 正常探针：Ok + 载荷被投影成 installed / version。
    assert_eq!(probes[0].probe_status, ProbeStatus::Ok);
    assert!(probes[0].installed);
    assert_eq!(probes[0].version.as_deref(), Some("1.0.0"));
    // panic 不传播：只记 Error，且不影响其它探针。
    assert_eq!(probes[1].probe_status, ProbeStatus::Error);
    assert!(!probes[1].installed);
    assert_eq!(probes[2].probe_status, ProbeStatus::Ok);
    assert!(!probes[2].installed);
    assert_eq!(probes[2].version, None);
}

/// 并行探测的第二条：**确定会卡住**的探针必须被判成 `Timeout`，且耗时等于阈值。
///
/// 用 `mpsc::Receiver::recv` 把探针永久阻塞（只有测试末尾 drop 掉 `Sender` 才会返回），
/// 这样「卡住」是结构保证而不是靠 sleep 猜时间：`elapsed_ms` 由
/// [`probe_clients`](super::report::probe_clients) 在超时分支直接写成 `timeout_ms`，
/// 与调度快慢无关，因此这个用例不会 flake。
#[test]
fn probe_clients_times_out_on_stuck_probe() {
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let specs = vec![ProbeSpec::new("stuck", move || {
        // 只有测试末尾 drop 掉 sender 之后这里才会返回。
        let _ = release_rx.recv();
        json!({"installed": true})
    })];
    let probes = probe_clients(specs, 50);
    assert_eq!(probes.len(), 1);
    assert_eq!(probes[0].name, "stuck");
    assert_eq!(probes[0].probe_status, ProbeStatus::Timeout);
    assert!(!probes[0].installed);
    // 超时分支的耗时固定写成阈值本身，与线程调度快慢无关。
    assert_eq!(probes[0].elapsed_ms, Some(50));
    // 放掉被阻塞的探测线程，避免它跟着进程一起被回收。
    drop(release_tx);
}

/// 账号数量分桶（保留旧入口）。
#[test]
fn account_bucket_covers_boundaries() {
    assert_eq!(account_bucket(0), "0");
    assert_eq!(account_bucket(1), "1-5");
    assert_eq!(account_bucket(5), "1-5");
    assert_eq!(account_bucket(6), "6-10");
    assert_eq!(account_bucket(11), "11-20");
    assert_eq!(account_bucket(21), "21-50");
    assert_eq!(account_bucket(51), "50+");
}

/// 落盘：扩展名白名单 / 空内容 / 父目录必须存在 / 超限，全部返回可读错误。
#[test]
fn save_report_validates_path_and_size() {
    let (dir, _) = temp_log("save");
    let target = dir.join("diagnostics.txt");

    let saved = save_report(&target.to_string_lossy(), "诊断内容").expect("正常保存");
    assert_eq!(saved["ok"], json!(true));
    assert_eq!(saved["bytes"], json!("诊断内容".len()));
    assert_eq!(std::fs::read_to_string(&target).expect("读回"), "诊断内容");

    assert!(save_report(&dir.join("d.md").to_string_lossy(), "x").is_ok());
    assert!(save_report("", "x").is_err());
    assert!(save_report(&dir.join("d.csv").to_string_lossy(), "x")
        .expect_err("csv 不在白名单")
        .contains(".txt"));
    assert!(save_report(&target.to_string_lossy(), "").is_err());
    assert!(save_report(&dir.join("missing").join("d.txt").to_string_lossy(), "x").is_err());
    let huge = "x".repeat(MAX_REPORT_BYTES + 1);
    assert!(save_report(&dir.join("big.txt").to_string_lossy(), &huge).is_err());

    std::fs::remove_dir_all(&dir).expect("清理临时目录");
}

/// 脱敏入口对整份报告文本同样成立。
#[test]
fn redact_text_is_exposed_for_report_level_masking() {
    let masked = redact_text("路径 /Users/alex/x 与 alex@example.com");
    assert!(!masked.contains("/Users/alex"));
    assert!(!masked.contains("alex@example.com"));
}

/// 凭据健康事实里的枚举标签（不依赖真实账号）。
#[test]
fn account_fact_state_labels() {
    let fact = AccountFact {
        index: 1,
        variant: "国内版".to_string(),
        source: "oauth".to_string(),
        source_inferred: false,
        token_kind: TokenKind::Plain,
        access: AccessState::Valid(5 * 3_600_000),
        refresh: TokenKind::Plain,
        refresh_expired: false,
        relogin: ReloginState { needed: false },
        enterprise: false,
        has_note: false,
        age_ms: None,
        last_event: None,
    };
    assert_eq!(fact.access.label(), "有效(剩余 5h)");
    assert_eq!(fact.relogin.label(), "否");
    assert_eq!(fact.token_kind.label(), "明文");
    assert_eq!(fact.token_kind.refresh_label(), "有");
    assert_eq!(TokenKind::Envelope.refresh_label(), "信封");
    assert_eq!(TokenKind::Missing.refresh_label(), "缺失");
}

/// `[凭据健康]` 每行字段齐全（含 refresh 是否过期），且不含身份信息。
#[test]
fn credential_health_line_lists_states_without_identity() {
    let now = 1_700_000_000_000i64;
    let accounts = vec![json!({
        "access_token": "ACCESS-SECRET",
        "refresh_token": "REFRESH-SECRET",
        "expiresAt": now + 5 * 3_600_000i64,
        "refreshTokenExpiresAt": now - 3_600_000i64,
        "credentialSource": "oauth",
        "variant": "cn",
        "uid": "uid-9",
        "email": "who@example.com",
        "nickname": "昵称",
    })];
    let mut account_facts = facts::account_facts(&accounts, now);
    facts::attach_account_events(
        &mut account_facts,
        &[facts::CredentialEvent {
            ts: now - 2 * 3_600_000,
            account: 1,
            variant: "cn".to_string(),
            action: "refreshed".to_string(),
            reason: "ok".to_string(),
            count: 1,
        }],
        now,
    );
    let (dir, log) = temp_log("cred-health");
    std::fs::write(&log, "").expect("空日志");
    let report_facts = ReportFacts {
        accounts: account_facts,
        ..Default::default()
    };
    let report = build_report(&input(), &base_sources(log, report_facts));
    let line = report
        .lines()
        .find(|line| line.trim_start().starts_with("#1 "))
        .unwrap_or_else(|| panic!("缺少 #1 行：\n{report}"));
    for needle in [
        "#1 国内版",
        "来源=oauth",
        "token=明文",
        "access=有效(剩余 5h)",
        "refresh=有(已过期)",
        "需重登=否",
        "最近刷新=refreshed(2h 前)",
    ] {
        assert!(line.contains(needle), "凭据健康行缺少 {needle}：{line}");
    }
    for secret in [
        "ACCESS-SECRET",
        "REFRESH-SECRET",
        "uid-9",
        "who@example.com",
        "昵称",
    ] {
        assert!(
            !report.contains(secret),
            "诊断包泄漏了 {secret}：\n{report}"
        );
    }
    std::fs::remove_dir_all(&dir).expect("清理临时目录");
}

/// `[刷新与保活]`：**关闭保活**与「很久没跑」必须能区分开。
///
/// 关闭后事件日志不再增长，若照旧渲染「距上次事件多久」，报告会永远显示「N 天前」——
/// 支持场景里会被当成「保活坏了」。因此 `keepalive_days <= 0` 时只改这一行为
/// 「后台保活已关闭」，其余字段（outcome 计数等）保持不变。
#[test]
fn refresh_section_distinguishes_disabled_keepalive_from_stale() {
    let (dir, log) = temp_log("refresh-section");
    std::fs::write(&log, "").expect("空日志");
    // 最后一次凭据事件在 10 天前：关闭保活后就是这个形态（不会再更新）。
    let events = vec![facts::CredentialEvent {
        ts: 1_700_000_000_123 - 10 * 86_400_000,
        account: 1,
        variant: "cn".to_string(),
        action: "refreshed".to_string(),
        reason: "ok".to_string(),
        count: 1,
    }];
    let line_for = |keepalive_days: Option<i64>| {
        let facts = ReportFacts {
            credential_events: events.clone(),
            keepalive_days,
            ..Default::default()
        };
        let report = build_report(&input(), &base_sources(log.clone(), facts));
        report
            .lines()
            .find(|line| line.contains("最近一轮保活"))
            .unwrap_or_else(|| panic!("缺少「最近一轮保活」行：\n{report}"))
            .trim()
            .to_string()
    };

    // 关闭：说清是「已关闭」，不再渲染天数。负值与 0 同义（保活实现用 `<= 0` 判关闭，
    // 手编配置写负数时报告不能显示成「N 天前」）。
    for days in [0, -1, i64::MIN] {
        let disabled = line_for(Some(days));
        assert_eq!(
            disabled, "最近一轮保活: 后台保活已关闭",
            "keepalive_days={days} 应当渲染成已关闭"
        );
    }

    // 未关闭：保持原口径（距上次事件多久）。
    let enabled = line_for(Some(7));
    assert!(
        enabled.contains("10d 前"),
        "启用保活时应给出距上次事件的时间：{enabled}"
    );

    // 读不到配置：退化成改造前的口径，不得误报「已关闭」。
    for days in [None, Some(1), Some(3)] {
        let line = line_for(days);
        assert!(
            !line.contains("已关闭"),
            "keepalive_days={days:?} 不得渲染成已关闭：{line}"
        );
    }

    // 关闭时其它字段一字不改（outcome 计数仍在）。
    let facts = ReportFacts {
        credential_events: events.clone(),
        keepalive_days: Some(0),
        ..Default::default()
    };
    let report = build_report(&input(), &base_sources(log, facts));
    assert!(report.contains("outcome 计数: refreshed=1"), "{report}");

    std::fs::remove_dir_all(&dir).expect("清理临时目录");
}

/// 推断来源用中文后缀标注：无 `credentialSource` 但含 `auth` + `account` → `local（推断）`；
/// 显式 `credentialSource: "local"` 不带后缀（有据可查的就不该说成推断）。
#[test]
fn inferred_source_is_marked_with_chinese_suffix() {
    let now = 1_700_000_000_000i64;
    let accounts = vec![
        json!({
            "access_token": "TOKEN-A",
            "auth": {"accessToken": "live-a"},
            "account": {"id": "account-a"},
        }),
        json!({
            "access_token": "TOKEN-B",
            "credentialSource": "local",
        }),
    ];
    let (dir, log) = temp_log("source-inferred");
    std::fs::write(&log, "").expect("空日志");
    let report_facts = ReportFacts {
        accounts: facts::account_facts(&accounts, now),
        ..Default::default()
    };
    let report = build_report(&input(), &base_sources(log, report_facts));
    let line_of = |index: &str| {
        report
            .lines()
            .find(|line| line.trim_start().starts_with(index))
            .unwrap_or_else(|| panic!("缺少 {index} 行：\n{report}"))
            .to_string()
    };
    let inferred = line_of("#1 ");
    assert!(
        inferred.contains("来源=local（推断）"),
        "推断来源应带中文后缀：{inferred}"
    );
    let explicit = line_of("#2 ");
    assert!(
        explicit.contains("来源=local "),
        "显式来源应原样输出：{explicit}"
    );
    assert!(
        !explicit.contains("（推断）"),
        "显式来源不得被标成推断：{explicit}"
    );
    std::fs::remove_dir_all(&dir).expect("清理临时目录");
}

/// 节流合并后的行带 `×N`，`outcome_counts` 按 `count` 求和（5 次失败不能只算 1 次）。
#[test]
fn throttled_event_shows_count_and_outcomes_sum_by_count() {
    let now = 1_700_000_000_000i64;
    let (dir, log) = temp_log("event-count");
    std::fs::write(&log, "").expect("空日志");
    let event = facts::CredentialEvent {
        ts: now,
        account: 3,
        variant: "cn".to_string(),
        action: "decrypt_failed".to_string(),
        reason: "decrypt_binding_missing".to_string(),
        count: 5,
    };
    let report_facts = ReportFacts {
        credential_events: vec![event.clone()],
        ..Default::default()
    };
    let report = build_report(&input(), &base_sources(log, report_facts));
    assert!(
        report.contains("decrypt_failed/decrypt_binding_missing ×5"),
        "合并事件应带 ×5：\n{report}"
    );

    // 空文件没有事件时不应冒出 `×1`。
    assert!(!report.contains("×1"), "count=1 不写后缀：\n{report}");

    // 事件文件里的 `count` 会被解析出来；缺省按 1。
    let events_path = dir.join("credential-events.jsonl");
    std::fs::write(
        &events_path,
        concat!(
            r#"{"ts":1700000000100,"account":3,"variant":"cn","action":"decrypt_failed","reason":"decrypt_binding_missing","count":5}"#,
            "\n",
            r#"{"ts":1700000000200,"account":4,"variant":"cn","action":"refreshed","reason":"ok"}"#,
            "\n"
        ),
    )
    .expect("写入事件文件");
    let parsed = facts::read_credential_events(&events_path, 10);
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].count, 5, "应解析出 count");
    assert_eq!(parsed[1].count, 1, "旧文件没有 count 按 1");

    // outcome 求和用 count，不按行数。
    let summed = facts::outcome_counts(&[
        facts::CredentialEvent {
            action: "refreshed".to_string(),
            ..event.clone()
        },
        facts::CredentialEvent {
            action: "refreshed".to_string(),
            count: 0,
            ..event
        },
    ]);
    let refreshed = summed
        .iter()
        .find(|(name, _)| *name == "refreshed")
        .map(|(_, count)| *count);
    assert_eq!(refreshed, Some(6), "5 + 归一后的 1（count=0 → 1）");

    std::fs::remove_dir_all(&dir).expect("清理临时目录");
}

/// issue #202：`persist_failed`（续期成功但没落盘）必须在 `[刷新与保活]` 里可见，
/// 且**不能**被算进成功（`refreshed`），也不是账号失效（`refresh_failed`）。
#[test]
fn refresh_section_counts_persist_failed_without_crediting_success() {
    let (dir, log) = temp_log("refresh-persist-failed");
    std::fs::write(&log, "").expect("空日志");
    let event = |action: &str, reason: &str, count: usize| facts::CredentialEvent {
        ts: 1_700_000_000_123,
        account: 1,
        variant: "cn".to_string(),
        action: action.to_string(),
        reason: reason.to_string(),
        count,
    };
    let facts = ReportFacts {
        credential_events: vec![
            event(
                crate::modules::credential_events::ACTION_PERSIST_FAILED,
                crate::modules::credential_events::REASON_ACCOUNT_WRITE_FAILED,
                2,
            ),
            event(
                crate::modules::credential_events::ACTION_REFRESHED,
                crate::modules::credential_events::REASON_OK,
                1,
            ),
        ],
        keepalive_days: Some(7),
        ..Default::default()
    };
    let report = build_report(&input(), &base_sources(log, facts));

    assert!(
        report.contains("persist_failed=2"),
        "未计入成功的次数必须出现在 outcome 计数里：\n{report}"
    );
    // 只有那 1 条真成功的算进 `refreshed`：没落盘的那 2 次不许混进去。
    assert!(
        report.contains("refreshed=1 "),
        "refreshed 只能统计真正落盘的成功：\n{report}"
    );
    assert!(
        report.contains("refresh_failed=0"),
        "落盘失败不是账号失效，不能记成 refresh_failed：\n{report}"
    );
    // 说明行要给出「为什么没算成功 + 查什么」。
    assert!(
        report.contains("账号库写入失败: 2 次"),
        "缺少落盘失败的说明行：\n{report}"
    );
    assert!(
        report.contains("已从成功计数中排除"),
        "说明行必须点明未计入成功：\n{report}"
    );
    assert!(
        report.contains("磁盘空间与账号库文件权限"),
        "说明行必须给出可操作下一步：\n{report}"
    );

    std::fs::remove_dir_all(&dir).expect("清理临时目录");
}

/// 计数行只在真的发生落盘失败时多出一行；没有该事件时报告逐行保持原样。
#[test]
fn refresh_section_omits_persist_failed_line_when_absent() {
    let (dir, log) = temp_log("refresh-no-persist-failed");
    std::fs::write(&log, "").expect("空日志");
    let facts = ReportFacts {
        credential_events: vec![facts::CredentialEvent {
            ts: 1_700_000_000_123,
            account: 1,
            variant: "cn".to_string(),
            action: crate::modules::credential_events::ACTION_REFRESHED.to_string(),
            reason: crate::modules::credential_events::REASON_OK.to_string(),
            count: 1,
        }],
        keepalive_days: Some(7),
        ..Default::default()
    };
    let report = build_report(&input(), &base_sources(log, facts));
    assert!(
        !report.contains("账号库写入失败"),
        "没有该事件时不该冒出说明行：\n{report}"
    );
    assert!(report.contains("persist_failed=0"), "{report}");

    std::fs::remove_dir_all(&dir).expect("清理临时目录");
}

/// outcome 计数名必须**全部**是凭据事件里真实存在的 action。
///
/// 回归保护：旧实现手写 `temporarily_failed` / `failed` 两名字面量，而事件日志里写的是
/// `refresh_failed`，于是这两项恒为 0 —— 「吊销了 3 个账号」在报告里显示 `failed=0`。
#[test]
fn outcome_counts_names_are_real_actions() {
    let events = vec![
        facts::CredentialEvent {
            ts: 1,
            account: 1,
            variant: "cn".to_string(),
            action: crate::modules::credential_events::ACTION_REFRESH_FAILED.to_string(),
            reason: crate::modules::credential_events::REASON_INVALID_GRANT.to_string(),
            count: 3,
        },
        facts::CredentialEvent {
            ts: 2,
            account: 2,
            variant: "cn".to_string(),
            action: crate::modules::credential_events::ACTION_PERSIST_FAILED.to_string(),
            reason: crate::modules::credential_events::REASON_ACCOUNT_WRITE_FAILED.to_string(),
            count: 2,
        },
    ];
    let counts = facts::outcome_counts(&events);
    for (name, _) in &counts {
        assert!(
            crate::modules::credential_events::ACTIONS.contains(name),
            "`{name}` 不是凭据事件的 action 取值，这一项在报告里永远是 0"
        );
    }
    let get = |wanted: &str| {
        counts
            .iter()
            .find(|(name, _)| *name == wanted)
            .map(|(_, count)| *count)
    };
    assert_eq!(get("refreshed"), Some(0), "没有 refreshed 事件就是 0");
    assert_eq!(get("refresh_failed"), Some(3), "吊销按 count 求和");
    assert_eq!(get("persist_failed"), Some(2), "落盘失败按 count 求和");
}

/// R12 / #54：诊断包要能自证「已摘除 N 条失效基线」（对外承诺的一条）。
#[test]
fn report_prints_removed_dangling_baselines() {
    let (dir, log) = temp_log("link-dangling");
    let facts = ReportFacts {
        link: Some(facts::LinkFacts {
            groups: 2,
            members: 3,
            active: 3,
            dangling_pairs: 4,
            ..Default::default()
        }),
        ..Default::default()
    };
    let report = build_report(&input(), &base_sources(log, facts));
    assert!(
        report.contains("已摘除失效基线: 4 条"),
        "诊断包缺少失效基线计数：\n{report}"
    );
    std::fs::remove_dir_all(&dir).ok();
}
