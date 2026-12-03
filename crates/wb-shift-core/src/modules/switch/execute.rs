//! 执行切换：switch_account 生命周期编排。
//!
//! # 凭据写入的互斥（issue #202）
//!
//! 切换在开头读一份账号快照，直到最后才把它写进官方认证文件——中间隔着关进程与
//! 恢复/复制/同步会话（最坏数分钟）。这段窗口里如果有一次令牌刷新落盘，快照就变成了
//! 旧令牌，写回去等于**静默写坏凭据**（WorkBuddy 一启动就掉线，切换还返回成功）。
//!
//! 因此写回只走 `auth_file::write_back_credentials`：它与令牌刷新共用同一把跨进程锁
//! （`locks/credentials.lock`），并在锁内重读账号库与官方文件、校验快照没有被磁盘超越。
//! 锁顺序见 `auth_file/sync.rs` 的文件头：本锁最外层，持锁期间不再获取任何其它锁。

use super::plan::*;
use super::*;
use crate::modules::automation_sync;

/// 切换账号。
///
/// `copy_session_ids` 非空时按路径 B 复制勾选会话（新 id，云端可同步）；
/// `sync_selections` 非空时把来源账号的新增内容同步到目标账号的关联会话（保留目标
/// sessionId、标题与自定义标题）。两者共用同一把档位操作锁，顺序执行、不重复写入。
///
/// `archive_claimed` 是 issue #61 方案 2 的**可选**开关（DTO 字段同名 `archiveClaimed`）：
/// 勾选后，仅对「获授权 + 确为本次新认领」的会话对（复制时把目标账号里内容相同的既有
/// 会话认领进组的那一批）补齐归档状态。取 `Option<bool>` 而不是 `bool` 是为了让
/// **存量调用不带该字段时逐字保持原语义**（`None` → `false` = 不归档、不生成凭据、
/// 不写目标库），旧宿主与旧前端因此不需要同步升级。
///
/// # 为什么这里允许 `too_many_arguments`（AGENTS 第 9 节四项）
///
/// 1. **理由**：这 7 个参数都是「一次切换请求」的显式输入（进度回调、账号 id、restart、
///    share_sessions、复制选择、同步选择、补归档开关），彼此没有可省略的默认组合；
///    打包成结构体只会让两个宿主（Tauri command 与 axum DTO）各多一层「请求体 → 结构体」
///    的映射，而这两个宿主本来就按字段逐项透传。
/// 2. **影响**：仅限本 crate 内的调用点（两个宿主 + 本模块测试）。没有序列化格式、没有
///    持久化字段、没有外部 ABI；加错参数会立刻是编译错误，不会静默漂移。
/// 3. **后续计划**：参数继续增长（例如再加批量选项）时，改为 `SwitchRequest` 结构体，
///    两个宿主按字段填充，本函数只收一份。
/// 4. **登记位置**：本注释；`docs/ARCHITECTURE.md` 的切换流程小节无需新增条目
///    （不是跨模块契约）。
#[allow(clippy::too_many_arguments)]
pub fn switch_account(
    progress_fn: Option<&ProgressFn>,
    account_id: &str,
    restart: bool,
    share_sessions: bool,
    copy_session_ids: &[String],
    sync_selections: &[SyncSelection],
    archive_claimed: Option<bool>,
) -> Result<Value, String> {
    // 缺省即关闭：既有偏好只决定前端预勾选状态，绝不在这里替用户打开。
    let archive_claimed = archive_claimed.unwrap_or(false);
    let progress = |message: &str| {
        eprintln!("[switch] progress: {message}");
        if let Some(p) = progress_fn {
            p(message);
        }
    };

    progress("开始切换账号…");
    // 这份快照会一直被用到最后的写回（中间是先关闭客户端、再恢复/复制/同步会话）。
    // 期间若发生了令牌刷新，快照就成了旧令牌 —— 写回前 `write_back_credentials` 会用
    // 锁内重读到的时间戳发现它并放弃写回（issue #202），不会覆盖刚续期的新令牌。
    let acc =
        account::find_account(account_id).ok_or_else(|| format!("账号不存在: {account_id}"))?;
    // 档位以账号自身为准：签名里的参数无法表达「用 A 档位操作 B 档位账号」。
    let variant = account::variant_of(&acc);
    let backup = auth_file::backup_auth_file(variant);

    let mut copy_report: Option<Value> = None;
    let mut session_report: Option<Value> = None;
    let mut sync_report: Option<Value> = None;
    let mut archive_report: Option<Value> = None;
    let mut recovery_report: Option<Value> = None;
    if restart {
        progress("正在关闭 WorkBuddy…");
        close_workbuddy(variant, 20)?;
        // 关进程后先恢复未完成的会话写入：恢复成功或复制侧可安全延后重试的失败
        // 不阻断切换；同步仍未完成、拿不到锁或中间产物异常则暂停启动（design §4 / §5）。
        let recovery = match session::recover_pending_session_operations(variant) {
            Ok(report) => report,
            Err(error) => {
                return Err(format!(
                    "无法恢复未完成的会话写入（{error}），已暂停切换与启动 WorkBuddy；请稍后重试"
                ));
            }
        };
        let blocking = recovery_blocks_startup(&recovery);
        if !recovery.is_empty() {
            recovery_report = Some(recovery_report_json(&recovery));
        }
        if blocking {
            let detail = recovery_blocking_detail(&recovery);
            return Err(format!(
                "检测到无法安全恢复的会话写入（{detail}），已暂停切换与启动 WorkBuddy；请先处理该会话后再试"
            ));
        }
        // 本次是否请求了会话写入；同时记下写入前已存在的未完成记录，供写入后比对。
        let ops_paths = SessionPaths::for_variant(variant);
        let attempts_session_writes = !copy_session_ids.is_empty()
            || !sync_selections.is_empty()
            // 补齐归档也是会话写入：它可能留下未完成操作，必须走同一道「不带着不一致的
            // 会话内容写认证并启动 App」的检查。
            || archive_claimed;
        let pending_before = if attempts_session_writes {
            pending_operation_ids(&ops_paths, variant)
        } else {
            BTreeSet::new()
        };
        if !copy_session_ids.is_empty() {
            progress("正在复制会话到目标账号…");
            // 复制失败本身只记进报告、不阻断切换；但若本次留下了未完成的写入，
            // 会在复制与同步都跑完后统一暂停切换与启动（见下方 pending 差集检查）。
            copy_report = Some(
                match session::copy_sessions_for_switch(&acc, copy_session_ids, false) {
                    Ok(report) => report,
                    // 档位锁被占用或无法建立互斥：此时可能另有会话写入正在进行，
                    // 不能当成普通复制失败后继续写认证并启动 App。锁失败文案前缀
                    // 由 session_link 提供，不在这里嗅探整句错误文案。
                    Err(error)
                        if error.starts_with(LOCK_BUSY_MESSAGE_PREFIX)
                            || error.starts_with(LOCK_UNAVAILABLE_MESSAGE_PREFIX) =>
                    {
                        return Err(format!(
                            "无法独占会话操作（{error}），已暂停切换与启动 WorkBuddy；请稍后重试"
                        ));
                    }
                    Err(error) => json!({"error": error}),
                },
            );
        }
        if !sync_selections.is_empty() {
            // 同步与复制顺序执行（同一把档位锁），不重复写入。
            progress("正在同步会话到目标账号…");
            sync_report = Some(
                match session::sync_sessions_for_switch(&acc, sync_selections) {
                    Ok(report) => report,
                    Err(error)
                        if error.starts_with(LOCK_BUSY_MESSAGE_PREFIX)
                            || error.starts_with(LOCK_UNAVAILABLE_MESSAGE_PREFIX) =>
                    {
                        return Err(format!(
                            "无法独占会话操作（{error}），已暂停切换与启动 WorkBuddy；请稍后重试"
                        ));
                    }
                    // 同步失败不阻断切换：契约与成功路径同形，错误挂在 errors 里。
                    Err(error) => json!({
                        "synced": [],
                        "skipped": [],
                        "errors": [{ "error": error }],
                    }),
                },
            );
        }
        if share_sessions {
            // 旧的「全体转移」兼容路径（默认关闭），Rust 版暂未实现
            session_report = Some(json!({"error": "share_sessions 兼容路径暂未在 Rust 版实现"}));
        }
        if archive_claimed {
            // 认领后补齐归档（issue #61 方案 2）。时机是硬约束：
            //   - 复制**已经返回**（上面那次调用内部的档位锁已释放），本步自己再取一次锁；
            //   - 仍在写回认证与启动 App 之前——登录态还是来源账号，补齐归档按它的身份读源行。
            // 只处理「获授权 + 确为本次新认领」的会话对；原本已关联的组不在此列。
            progress("正在补齐新认领会话的归档状态…");
            let claims = copy_report
                .as_ref()
                .map(session::claimed_pairs_from_report)
                .unwrap_or_default();
            archive_report = Some(match session::archive_claimed_sessions(&acc, &claims) {
                Ok(report) => report,
                // 锁失败与复制/同步同口径：此时可能另有会话写入正在进行，不能当作普通失败
                // 继续写认证并启动 App。
                Err(error)
                    if error.starts_with(LOCK_BUSY_MESSAGE_PREFIX)
                        || error.starts_with(LOCK_UNAVAILABLE_MESSAGE_PREFIX) =>
                {
                    return Err(format!(
                        "无法独占会话操作（{error}），已暂停切换与启动 WorkBuddy；请稍后重试"
                    ));
                }
                // 其它失败不阻断切换（归档是补齐动作）：契约与成功路径同形，错误挂在 errors 里。
                Err(error) => json!({
                    "attempted": 0,
                    "archived": [],
                    "pending": [],
                    "skipped": [],
                    "errors": [{ "error": error }],
                    "temporaryFiles": [],
                }),
            });
        }
        // 本次复制/同步新留下的未完成操作：不带着不一致的会话内容写认证并启动 App
        // （design §5 / R5）。未完成写入也不在这里被报告成成功——错误已在各自报告里，
        // 这里只决定「暂停」。未开始写入的失败（预览过期、源会话被删等）不产生操作记录，
        // 因此仍然只是跳过该项、继续切号。
        if attempts_session_writes {
            let created = newly_unfinished_writes(
                &pending_before,
                session_link::pending_operations(&ops_paths, variant),
            );
            if !created.is_empty() {
                return Err(format!(
                    "本次会话写入未完成（{}），已暂停切换与启动 WorkBuddy；请重试，下次切号会先完成恢复",
                    unfinished_writes_detail(&created)
                ));
            }
        }
    } else {
        // restart=false 表示本次不做任何会话写入；携带写入意图时显式拒绝该会话操作，
        // 不能静默丢弃（design §4.1）。
        let (copy, sync, archive) = reject_session_writes_without_restart(
            !copy_session_ids.is_empty(),
            !sync_selections.is_empty(),
            archive_claimed,
        );
        copy_report = copy;
        sync_report = sync;
        archive_report = archive;
    }
    // 界面设置跨账号同步：必须在关闭客户端之后、写入认证之前完成——此时源账号仍是
    // 「当前登录」，目标账号的 preferences 还没有被客户端重写；restart=false 时只回报跳过。
    progress("正在同步界面设置…");
    let source_uid = auth_file::read_auth_file(variant)
        .and_then(|auth| {
            auth.get("account")
                .and_then(|account| account.get("uid"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();
    let target_uid = account::get_str(&acc, "uid").unwrap_or_default();
    let settings_report = settings_sync::sync_on_switch(
        &settings_sync::SettingsSyncContext::production(),
        variant,
        &source_uid,
        &target_uid,
        restart,
    );

    // 自动化定时任务（R5-11）：只在客户端已关闭（restart）且用户开启同步时执行。
    // 失败不阻断认证切换——与会话复制同口径，结论进报告让用户自己判断。
    let automation_report = if restart
        && automation_sync::is_enabled(&crate::modules::session::SessionPaths::for_variant(variant))
    {
        progress("正在同步自动化任务…");
        Some(automation_sync::sync(&source_uid, &target_uid, variant))
    } else {
        None
    };

    progress("正在写入认证文件…");
    // 写回是唯一会改动官方登录态的一步：抢凭据写入锁 → 锁内重读 → 校验快照未过时 → 原子写。
    // 抢不到锁或快照已被刷新超越都返回 Err（不写入、不返回成功），见 issue #202。
    auth_file::write_back_credentials(&acc, variant)?;
    if restart {
        progress("正在启动 WorkBuddy…");
        launch_workbuddy(variant, Some(&progress))?;
    }
    progress("切换完成");

    // 「最近切换」时间戳（issue #184）：只在认证文件已写入、WorkBuddy 已启动之后记录。
    // 失败只影响卡片徽标与排序，不得回滚切换、不得让切换报错（见 `touch_last_used` 注释）。
    let _ = account::touch_last_used(account_id, "workbuddy");

    let mut result = json!({
        "ok": true,
        "account": account::account_display_name(&acc),
        "variant": variant.as_str(),
        "backup": backup.map(|p| p.to_string_lossy().to_string()),
    });
    if let Some(c) = copy_report {
        result["sessionCopy"] = c;
    }
    if let Some(s) = session_report {
        result["sessionShare"] = s;
    }
    if let Some(s) = sync_report {
        result["sessionSync"] = s;
    }
    // 归档补齐回执（issue #61）：只在本次勾选时才出现，形状恒定为
    // `{attempted, archived, pending, skipped, errors}`，前端据此分别计数。
    if let Some(a) = archive_report {
        result["sessionArchive"] = a;
    }
    if let Some(r) = recovery_report {
        result["sessionRecovery"] = r;
    }
    result["settingsSync"] = settings_report;
    if let Some(a) = automation_report {
        result["automationSync"] = a;
    }
    Ok(result)
}
