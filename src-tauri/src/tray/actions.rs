//! 托盘点击 / 轻量模式 / 签到 / 排障入口与更新动作。

use super::*;

/// 切换进度的最长静默间隔（ms）：超过这个时间没有任何 `switch-progress` 事件，
/// 就认为这次切换已经结束或已异常中断，把「退出应用」解禁。
///
/// 切换的几个长阶段（关进程、复制会话）会安静几十秒，因此不能取得太短；
/// 取 20 秒既能覆盖阶段间隙，又不会在一次失败切换后把退出项锁住太久。
const SWITCH_BUSY_LEASE_MS: i64 = 20_000;

/// 轻量模式成功后的 tooltip（含实测释放量，见清单 R7-09）。
pub(crate) const LIGHTWEIGHT_TOOLTIP: &str = "轻量模式：已释放主界面（约 548 MB）";

/// 轻量模式切换失败的通知标题。
pub(crate) const LIGHTWEIGHT_FAILED_TITLE: &str = "轻量模式切换失败";
/// 主界面重建失败的通知标题。
pub(crate) const REBUILD_FAILED_TITLE: &str = "主界面重建失败";
/// 主界面重建失败的通知正文（重试一次后仍失败才会出现）。
pub(crate) const REBUILD_FAILED_BODY: &str = "主界面重建失败，请退出应用后重开";

/// 主窗口重建的尝试次数：第一次失败后立即重试一次（WebView2 首次创建偶发失败）。
const REBUILD_ATTEMPTS: usize = 2;
static KEEPALIVE_OVERDUE_COUNT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

// ---------------------------------------------------------------------------
// 轻量模式
// ---------------------------------------------------------------------------

/// 轻量模式的状态推导结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LightweightState {
    /// 事实：主界面是否已释放（`get_webview_window("main").is_none()`）。
    pub(crate) active: bool,
    /// 缓存是否已经与事实脱节（脱节时调用方必须回写缓存）。
    pub(crate) cache_stale: bool,
}

/// 轻量模式状态推导（**纯函数**）：窗口是否存在 × 缓存标志四象限。
///
/// R7-09 的判定口径：`active` 只看事实（窗口不在 = 已释放），
/// `cache_stale` 用于发现「缓存说的和事实不一致」——此时勾选必须跟着事实走，
/// 缓存被覆盖，而不是反过来。
pub(crate) fn lightweight_state(window_exists: bool, cached: bool) -> LightweightState {
    let active = !window_exists;
    LightweightState {
        active,
        cache_stale: active != cached,
    }
}

/// 事实来源：主窗口的 WebView 是否已经不存在。
///
/// **只在「用户刚点了某个入口」这类已经不可能落在派发中途的场合使用**（判定方向、
/// 决定要不要重建窗口）。刚 `destroy()` 完就回读它会读到旧值，原因见
/// [`menu_lightweight_active`]；那种场合改用 [`apply_lightweight_active`]。
pub(crate) fn lightweight_fact<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.get_webview_window(MAIN_WINDOW_LABEL).is_none()
}

/// 菜单勾选的取值口径（**纯函数**）：事实表 × 权威缓存。
///
/// 为什么不是只用 [`lightweight_fact`] —— R7-09 首次实机的唯一缺陷就出在这里：
/// 窗口的**登记是同步的**（`tauri/src/manager/window.rs` 的 `attach_window` 直接把
/// 窗口插进 windows 表），而**注销是事件驱动的**：`destroy()` 只是把窗口销毁并要求
/// 事件循环稍后派发 `WindowEvent::Destroyed`，tauri 要等那一轮才调
/// `manager.on_window_close`（`tauri/src/app.rs:2544` 的 `on_event_loop_event`）把
/// label 摘掉；tao 在回调内部还会把新事件**缓冲**到本轮结束再派发
/// （`tao/src/platform_impl/windows/event_loop/runner.rs:143` 的 `should_buffer`）。
/// 所以「在菜单回调里 `destroy()` 之后立刻读表」一定读到「窗口还在」，
/// 勾选被写成 false，之后再没有任何代码去纠正 —— 用户看到的就是「轻量模式明明已激活，
/// 菜单里却没有勾」。
///
/// 取「事实 ∨ 缓存」而不是只取缓存：两者的偏差只可能来自上面那段延迟派发
/// （表说窗口还在、缓存说已释放），此时缓存才是刚亲手做完那件事的人写下的事实；
/// 反过来「表里没有窗口」也必须立刻显示勾选，任何人都不能把它盖掉。
pub(crate) fn menu_lightweight_active(fact: bool, cached: bool) -> bool {
    fact || cached
}

/// 写入权威状态：**只有真正改变「窗口是否存在」的代码**才调用它。
///
/// 与 [`sync_lightweight_state`] 的区别是数据来源：这里不信事实表的回读，直接落账——
/// 调用方刚亲手销毁 / 刚亲手建出窗口，比一张延迟一轮派发的表可信（见
/// [`menu_lightweight_active`]）。
///
/// 落账后回读一次原生 `CheckMenuItem` 的勾选：平台后端若没接受这次写入，
/// 会留下一条 error.log，避免「勾选看不见」再次只能靠肉眼猜。
pub(crate) fn apply_lightweight_active(active: bool) {
    LIGHTWEIGHT_MODE.store(active, Ordering::Release);
    let readback = with_setters(|setters| {
        (setters.lightweight)(active);
        (setters.lightweight_checked)()
    })
    // 外层 `None` = 句柄还没登记，内层 `None` = 回读不到：两种都不构成「写入失败」的证据。
    .flatten();
    match readback {
        Some(state) if state != active => error_log::record(
            "tray",
            "托盘勾选写入未生效",
            &format!("期望 {active}，回读 {state}"),
        ),
        _ => {}
    }
}

/// 轻量模式失败时的用户文案（固定前缀 + 原始错误）。
pub(crate) fn lightweight_failure_message(detail: &str) -> String {
    format!("{LIGHTWEIGHT_FAILED_TITLE}：{detail}")
}

pub(crate) fn toggle_lightweight<R: Runtime>(app: &AppHandle<R>) {
    // 判定走事实来源，缓存只作展示；窗口被别处销毁（含上一次失败的 destroy，
    // 或用户点过 ✕）时也能得到正确方向。
    if lightweight_fact(app) {
        exit_lightweight(app);
    } else {
        enter_lightweight(app);
    }
}

/// 释放主界面：`destroy()` 掉 main 窗口，失败则回退 `hide()` 并如实报告。
pub(crate) fn enter_lightweight<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        if let Err(error) = window.destroy() {
            // 不再静默：至少把界面从屏幕上收走（hide 不会释放 WebView2），
            // 再把真实原因写进 error.log 并弹通知。
            let _ = window.hide();
            lightweight_failed(app, &error.to_string());
            return;
        }
    }
    apply_dock_visible(app, false);
    emit_main_window_visible(app, false);
    // `destroy()` 已经返回 Ok = 窗口确实没了，直接落账；**不要**在这里回读事实表：
    // tauri 要等事件循环下一轮才把窗口从表里摘掉，此刻回读一定是旧值（R7-09 缺陷根因，
    // 详见 `menu_lightweight_active` 的注释）。
    apply_lightweight_active(true);
    show_lightweight_tooltip(app);
    hint_lightweight_once(app);
}

/// 恢复主界面：按配置重建（失败重试一次），再 show / unminimize / focus。
pub(crate) fn exit_lightweight<R: Runtime>(app: &AppHandle<R>) {
    // Regular / dock 先恢复：否则 from_config 建出来的窗口可能落在 Accessory 态。
    apply_dock_visible(app, true);
    if app.get_webview_window(MAIN_WINDOW_LABEL).is_none() {
        if let Err(detail) = rebuild_main_window(app) {
            error_log::record("tray", REBUILD_FAILED_TITLE, &detail);
            notify_user(app, REBUILD_FAILED_TITLE, REBUILD_FAILED_BODY);
            // 窗口没建起来：把任务栏 / Dock 入口退回托盘形态，避免留一个点不开的空项。
            apply_dock_visible(app, false);
            sync_lightweight_state(app);
            refresh_tray_menu(app);
            return;
        }
    }
    // 窗口已存在：Windows 的 skip_taskbar 在重建前是空操作，这里再恢复一次。
    apply_dock_visible(app, true);
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    emit_main_window_visible(app, true);
    // 窗口刚建出来（登记是同步的），勾选直接落账为「未激活」；随后整张重建一次，
    // 让更新 / 退出项也跟上最新状态。
    apply_lightweight_active(false);
    refresh_tray_menu(app);
}

/// 按 `tauri.conf.json` 里的 `main` 配置重建主窗口；失败重试一次。
fn rebuild_main_window<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == MAIN_WINDOW_LABEL)
        .cloned()
        .ok_or_else(|| "配置里没有 label = main 的窗口定义".to_string())?;
    let mut last_error = String::new();
    for _ in 0..REBUILD_ATTEMPTS {
        match WebviewWindowBuilder::from_config(app, &config).and_then(|builder| builder.build()) {
            Ok(_) => return Ok(()),
            Err(error) => last_error = error.to_string(),
        }
    }
    Err(last_error)
}

/// 轻量模式切换失败：日志 + 通知 + 勾选回到事实。
fn lightweight_failed<R: Runtime>(app: &AppHandle<R>, detail: &str) {
    let message = lightweight_failure_message(detail);
    error_log::record("tray", LIGHTWEIGHT_FAILED_TITLE, detail);
    notify_user(app, LIGHTWEIGHT_FAILED_TITLE, &message);
    sync_lightweight_state(app);
    refresh_tray_menu(app);
}

/// 成功进入轻量模式后的 tooltip：8 秒后由 `restore_tooltip_after` 复位。
fn show_lightweight_tooltip<R: Runtime>(app: &AppHandle<R>) {
    let generation = bump_tooltip_generation();
    set_tray_tooltip(app, LIGHTWEIGHT_TOOLTIP);
    restore_tooltip_after(app.clone(), generation);
}

// ---------------------------------------------------------------------------
// 忙态（「退出应用」保护）
// ---------------------------------------------------------------------------

/// 切换是否仍在进行（`switch-progress` 租约未过期）。
pub(crate) fn switch_busy() -> bool {
    let until = SWITCH_BUSY_UNTIL_MS.load(Ordering::Acquire);
    until > 0 && crate::modules::config::now_ms() < until
}

/// 当前忙态：切换 > 签到 > 清理 > 更新下载（同一时刻只可能有一项真正在跑）。
pub(crate) fn current_busy() -> TrayBusy {
    if switch_busy() {
        return TrayBusy::Switch;
    }
    if CHECKIN_BUSY.load(Ordering::Acquire) {
        return TrayBusy::Checkin;
    }
    // 清理请求的在飞计数由 `commands::storage` 维护（见 `CleanBusyGuard`）：
    // 中途退出会留下半完成的库与回收站，所以清理期间同样禁用退出。
    if crate::commands::clean_in_flight() {
        return TrayBusy::Clean;
    }
    if matches!(
        crate::update_service::snapshot().phase,
        UpdatePhase::Downloading
    ) {
        return TrayBusy::Update;
    }
    TrayBusy::None
}

/// 记录一次切换进度：续租「切换进行中」，并在租约到期后解禁退出项。
///
/// 切换没有「结束」事件（`commands/switch.rs` 只推进度），因此用**租约**建模：
/// 每条进度把截止时间推到 20 秒后；到期仍无新进度就重新计算菜单。
/// 每条进度都会登记一个带代际的清理任务，被后续进度顶掉的任务直接返回，
/// 不会提前解禁。
pub(crate) fn mark_switch_busy<R: Runtime>(app: &AppHandle<R>) {
    let generation = SWITCH_BUSY_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    let was_busy = switch_busy();
    SWITCH_BUSY_UNTIL_MS.store(
        crate::modules::config::now_ms() + SWITCH_BUSY_LEASE_MS,
        Ordering::Release,
    );
    if !was_busy {
        refresh_tray_menu(app);
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(SWITCH_BUSY_LEASE_MS as u64)).await;
        if SWITCH_BUSY_GENERATION.load(Ordering::Acquire) != generation {
            return;
        }
        SWITCH_BUSY_UNTIL_MS.store(0, Ordering::Release);
        refresh_tray_menu(&app);
    });
}

/// 订阅宿主的 `switch-progress` 事件（`commands/switch.rs` 已在推，托盘只读）。
pub(crate) fn watch_switch_progress<R: Runtime>(app: &AppHandle<R>) {
    let handle = app.clone();
    let _ = app.listen("switch-progress", move |_event| {
        mark_switch_busy(&handle);
    });
}

// ---------------------------------------------------------------------------
// 退出
// ---------------------------------------------------------------------------

/// 退出应用；忙态下不退出（菜单项已禁用，这里再兜一层并说明原因）。
pub(crate) fn quit_app<R: Runtime>(app: &AppHandle<R>) {
    if let Some(reason) = current_busy().reason() {
        // 兜底：菜单项本该是灰的，走到这里说明状态刚刚变化，顺手把菜单同步一次。
        refresh_tray_menu(app);
        let generation = bump_tooltip_generation();
        set_tray_tooltip(app, &format!("{reason}，暂不能退出"));
        restore_tooltip_after(app.clone(), generation);
        return;
    }
    app.exit(0);
}

// ---------------------------------------------------------------------------
// 签到 / 更新
// ---------------------------------------------------------------------------

pub(crate) struct CheckinBusyGuard<R: Runtime> {
    pub(crate) app: AppHandle<R>,
}

impl<R: Runtime> Drop for CheckinBusyGuard<R> {
    fn drop(&mut self) {
        CHECKIN_BUSY.store(false, Ordering::Release);
        // 原地改文案，不重建整张菜单：签到结束时用户很可能正开着菜单。
        sync_checkin_items(&self.app);
    }
}

pub(crate) fn start_checkin_all<R: Runtime>(app: &AppHandle<R>) {
    if crate::is_screenshot_demo() {
        set_tray_tooltip(app, "README 截图演示模式");
        return;
    }
    if CHECKIN_BUSY
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    bump_tooltip_generation();
    sync_checkin_items(app);
    set_tray_tooltip(app, "正在签到…");

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _busy = CheckinBusyGuard { app: app.clone() };
        // 托盘「一键签到」保持立即语义，不遵守签到时间段（respect_window=false）。
        let payload = checkin::run_checkin_all(None, false).await;
        let text = format_checkin_tooltip(&payload);
        if checkin_succeeded(&payload) {
            notify_checkin(&app, &text);
        } else {
            let generation = bump_tooltip_generation();
            set_tray_tooltip(&app, &text);
            restore_tooltip_after(app, generation);
        }
    });
}

/// 托盘「检查更新」：用户主动触发，force=true 绕过 core 的 6 小时缓存。
///
/// 菜单回调和「一键签到」同在主线程，异步检查必须 spawn（见 `start_checkin_all`）。
pub(crate) fn start_update_check<R: Runtime>(app: &AppHandle<R>) {
    if crate::is_screenshot_demo() {
        set_tray_tooltip(app, "README 截图演示模式");
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = crate::update_service::check(&app, None, true).await;
    });
}

/// 托盘「升级到 vX.Y.Z」/「更新失败，点击重试」：启动后台下载。
///
/// 互斥与演示模式短路都在更新服务内（下载是长任务，托盘不持有它的生命周期）。
pub(crate) fn start_update_download<R: Runtime>(app: &AppHandle<R>) {
    if crate::is_screenshot_demo() {
        set_tray_tooltip(app, "README 截图演示模式");
        return;
    }
    let _ = crate::update_service::start_download(app, None);
}

/// 托盘「重启以完成升级」：安装已下载的包并重启。
///
/// 安装会解压整包 / 替换应用（macOS 未授权时弹系统授权框），必须离开主线程执行。
pub(crate) fn start_update_restart<R: Runtime>(app: &AppHandle<R>) {
    if crate::is_screenshot_demo() {
        set_tray_tooltip(app, "README 截图演示模式");
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = crate::update_service::restart(&app).await;
    });
}

pub(crate) fn notify_checkin<R: Runtime>(app: &AppHandle<R>, body: &str) {
    notify_user(app, "WorkBuddy Shift", body);
}

/// 投递一条系统通知（标题 + 正文）。
pub(crate) fn notify_user<R: Runtime>(app: &AppHandle<R>, title: &str, body: &str) {
    let _ = app.notification().builder().title(title).body(body).show();
}

pub(crate) fn notify_keepalive_overdue<R: Runtime>(app: &AppHandle<R>, summary: &Value) {
    let Some(accounts) = summary.get("overdueAccounts").and_then(Value::as_array) else {
        return;
    };
    let previous = KEEPALIVE_OVERDUE_COUNT.swap(accounts.len(), Ordering::AcqRel);
    if previous != accounts.len()
        && crate::update_service::snapshot().phase != UpdatePhase::Downloading
        && !CHECKIN_BUSY.load(Ordering::Acquire)
    {
        reset_tray_tooltip(app);
    }
    for body in crate::modules::notifications::record_keepalive_overdue(accounts) {
        notify_user(
            app,
            crate::modules::notifications::KEEPALIVE_NOTIFICATION_TITLE,
            &body,
        );
    }
}

/// 是否应弹签到完成通知。
///
/// `inactive`（该档位未开放签到活动，如国际版）不是失败：它既不算成功也不重试，
/// 因此不阻断通知；`error` 仍然算失败。
pub(crate) fn checkin_succeeded(value: &Value) -> bool {
    let Some(accounts) = value.get("accounts").and_then(Value::as_array) else {
        return false;
    };
    !accounts.is_empty()
        && accounts.iter().all(|account| {
            matches!(
                account.get("result").and_then(Value::as_str),
                Some("success" | "already" | "inactive")
            )
        })
}

pub(crate) fn restore_tooltip_after<R: Runtime>(app: AppHandle<R>, generation: u64) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(CHECKIN_TOOLTIP_RESTORE_SECS)).await;
        if TOOLTIP_GENERATION.load(Ordering::Acquire) == generation {
            set_tray_tooltip(&app, &passive_tooltip());
        }
    });
}

pub(crate) fn bump_tooltip_generation() -> u64 {
    TOOLTIP_GENERATION.fetch_add(1, Ordering::AcqRel) + 1
}

pub(crate) fn set_tray_tooltip<R: Runtime>(app: &AppHandle<R>, text: &str) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(text));
    }
}

/// 更新服务写入 tooltip（下载进度）。
///
/// 先 bump generation：任何迟到的签到 tooltip 恢复计时器都会因代际不符而放弃，
/// 不会把下载进度覆盖回默认文案。
pub(crate) fn set_update_tooltip<R: Runtime>(app: &AppHandle<R>, text: &str) {
    bump_tooltip_generation();
    set_tray_tooltip(app, text);
}

/// 更新流程结束（完成 / 失败）后复位 tooltip。
pub(crate) fn reset_tray_tooltip<R: Runtime>(app: &AppHandle<R>) {
    bump_tooltip_generation();
    set_tray_tooltip(app, &passive_tooltip());
}

fn passive_tooltip() -> String {
    keepalive_tooltip_label(KEEPALIVE_OVERDUE_COUNT.load(std::sync::atomic::Ordering::Acquire))
        .unwrap_or_else(|| DEFAULT_TOOLTIP.to_string())
}

pub(crate) fn keepalive_tooltip_label(overdue_count: usize) -> Option<String> {
    (overdue_count > 0).then(|| format!("账号续期逾期 {overdue_count} 个"))
}

pub(crate) fn format_checkin_tooltip(value: &Value) -> String {
    if value.get("status").and_then(Value::as_str) == Some("skipped")
        && value.get("reason").and_then(Value::as_str) == Some("already_running")
    {
        return "签到任务正在进行，请稍后再试".to_string();
    }
    let Some(accounts) = value.get("accounts").and_then(Value::as_array) else {
        return "没有可签到的账号".to_string();
    };
    if accounts.is_empty() {
        return "没有可签到的账号".to_string();
    }

    let mut ok = 0;
    let mut already = 0;
    let mut err = 0;
    let mut inactive = 0;
    for account in accounts {
        match account.get("result").and_then(Value::as_str) {
            Some("success") => ok += 1,
            Some("already") => already += 1,
            Some("error") => err += 1,
            Some("inactive") => inactive += 1,
            _ => {}
        }
    }
    let mut text = format!("签到完成：成功 {ok}，已签 {already}，失败 {err}");
    // 国际版无签到活动：单列「未开放」，避免被误读成失败或漏报。
    if inactive > 0 {
        text.push_str(&format!("，未开放 {inactive}"));
    }
    text
}
