//! groups 域的 HTTP handler。

use axum::extract::rejection::JsonRejection;
use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;

use crate::api::*;
use std::collections::HashMap;
use wb_shift_core::modules::variant::WbVariant;
use wb_shift_core::modules::*;

/// 旧版导入检测的缺省客户端（提示条在启动时就会问一次，漏传不该报错）。
const DEFAULT_SESSION_CLIENT: &str = "workbuddy";

/// 解析「客户端 + 档位范围」共同前缀。空 `client` 保留改造前的 `缺少 client` 文案。
fn client_scope(
    client: &str,
    variant_scope: Option<&str>,
) -> Result<(session_groups::SessionClient, Option<WbVariant>), String> {
    if client.trim().is_empty() {
        return Err("缺少 client".to_string());
    }
    let client = session_groups::SessionClient::parse(client)?;
    let scope = session_groups::parse_variant_scope(variant_scope)?;
    Ok((client, scope))
}

pub(crate) async fn api_list_session_groups(
    body: Result<Json<SessionGroupListRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let (client, scope) = match client_scope(&request.client, request.variant_scope.as_deref()) {
        Ok(value) => value,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::list(client, scope) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

pub(crate) async fn api_get_session_group(
    body: Result<Json<SessionGroupRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let (client, scope) = match client_scope(&request.client, request.variant_scope.as_deref()) {
        Ok(value) => value,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::detail(client, scope, &request.group_id) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

pub(crate) async fn api_preview_session_group_pair(
    body: Result<Json<SessionGroupPairPreviewRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let (client, scope) = match client_scope(&request.client, request.variant_scope.as_deref()) {
        Ok(value) => value,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::preview_pair(
        client,
        scope,
        &request.group_id,
        &request.source_member_id,
        &request.target_member_id,
    ) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

pub(crate) async fn api_sync_session_group_pair(
    body: Result<Json<SessionGroupPairSyncRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let (client, scope) = match client_scope(&request.client, request.variant_scope.as_deref()) {
        Ok(value) => value,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::sync_pair(
        client,
        scope,
        &request.group_id,
        &request.source_member_id,
        &request.target_member_id,
        &request.preview_token,
        &request.mode,
        request.restart,
    ) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

pub(crate) async fn api_sync_session_group_unify(
    body: Result<Json<SessionGroupUnifyRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let (client, scope) = match client_scope(&request.client, request.variant_scope.as_deref()) {
        Ok(value) => value,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    // 目标副本的结构与业务校验留在 core（桌面端同一份实现、同一套错误文案）。
    let targets = match serde_json::from_value::<Vec<session_groups::GroupUnifyTarget>>(
        serde_json::Value::Array(request.targets),
    ) {
        Ok(value) => value,
        Err(error) => {
            return json_err(
                format!("目标副本参数无效：{error}"),
                StatusCode::BAD_REQUEST,
            )
        }
    };
    match session_groups::sync_unify_batch(
        client,
        scope,
        &request.group_id,
        &request.source_member_id,
        &targets,
        request.restart,
    ) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

pub(crate) async fn api_sync_session_group_safe_batch(
    body: Result<Json<SessionGroupSyncSafeRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let (client, scope) = match client_scope(&request.client, request.variant_scope.as_deref()) {
        Ok(value) => value,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::sync_safe_batch(client, scope, &request.group_id, request.restart) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

/// 跨组安全批量同步：只同步可安全快进的副本，分歧组整组跳过（原因在 `skippedGroups`）。
///
/// 编辑器生命周期由 core 统一收口（全量就绪后只关 / 开一次）；宿主层只做参数解析。
pub(crate) async fn api_sync_all_session_groups_safe(
    body: Result<Json<SessionGroupSyncAllSafeRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let (client, scope) = match client_scope(&request.client, request.variant_scope.as_deref()) {
        Ok(value) => value,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::sync_all_safe(client, scope, &request.group_ids, request.restart) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

pub(crate) async fn api_add_session_group_member(
    body: Result<Json<SessionGroupAddMemberRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let (client, scope) = match client_scope(&request.client, request.variant_scope.as_deref()) {
        Ok(value) => value,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::add_member(
        client,
        scope,
        &request.group_id,
        &request.source_member_id,
        &request.target_account_id,
        request.restart,
    ) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

pub(crate) async fn api_copy_linked_sessions(
    body: Result<Json<CopyLinkedSessionsRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    // 档位由请求显式给出：只有 CodeBuddy IDE 需要（`cn` / `ai`），其余客户端必须留空
    // （多传会被 `parse_variant_scope` + `validate_scope` 拒绝，不静默忽略）。
    let (client, scope) = match client_scope(&request.client, request.variant_scope.as_deref()) {
        Ok(value) => value,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::copy_linked_sessions(
        client,
        scope,
        &request.source_account_id,
        &request.target_account_id,
        &request.session_ids,
        request.restart,
    ) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

pub(crate) async fn api_vscode_restart_precheck(
    body: Result<Json<VscodeRestartPrecheckRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    json_ok(session_groups::vscode_restart_precheck(
        &request.target_account_ids,
    ))
}

/// JetBrains 侧的运行中预检（与 VS Code 版同形，供前端复用同一套确认框）。
pub(crate) async fn api_jetbrains_restart_precheck(
    body: Result<Json<JetbrainsRestartPrecheckRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    json_ok(session_groups::jetbrains_restart_precheck(
        &request.target_account_ids,
    ))
}

/// 取消关联：只解除管理关系，不触碰账号内的会话内容。
pub(crate) async fn api_unlink_session_group_member(
    body: Result<Json<SessionGroupUnlinkRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let (client, scope) = match client_scope(&request.client, request.variant_scope.as_deref()) {
        Ok(value) => value,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::remove_member(client, scope, &request.group_id, &request.member_id) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

/// 删除会话组：组内所有成员一起解除关联，只解除管理关系，不触碰账号内的会话内容。
pub(crate) async fn api_delete_session_group(
    body: Result<Json<SessionGroupRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let (client, scope) = match client_scope(&request.client, request.variant_scope.as_deref()) {
        Ok(value) => value,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::delete_group(client, scope, &request.group_id) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

/// 批量删除关联组：整批一次锁、一次写盘，只解除管理关系，不触碰账号内的会话内容。
///
/// 未知 id 进 `notFound`、不影响其余组的删除（并发删除 / 切换客户端都会造成）。
pub(crate) async fn api_delete_session_groups(
    body: Result<Json<SessionGroupBatchDeleteRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let (client, scope) = match client_scope(&request.client, request.variant_scope.as_deref()) {
        Ok(value) => value,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::delete_groups(client, scope, &request.group_ids) {
        Ok(outcome) => json_ok(outcome.report(client)),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

/// 批量清理失效关联组：组内所有成员指向的会话行都已不存活时才删整组。
///
/// `dryRun` 只统计不写盘；真删会先备份关联记录。判定不可用时 core 返回可读错误（不 fail-open）。
pub(crate) async fn api_prune_session_groups(
    body: Result<Json<SessionGroupPruneRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let (client, scope) = match client_scope(&request.client, request.variant_scope.as_deref()) {
        Ok(value) => value,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::prune_dead_groups(client, scope, request.dry_run) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

/// 修复关联主表：摘除引用了不存在成员的配对基线并落盘（只清理同步进度）。
///
/// 结构性损坏不猜，返回明确错误；没有可修条目时不写盘。
pub(crate) async fn api_repair_session_links(
    body: Result<Json<SessionLinkRepairRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let (client, scope) = match client_scope(&request.client, request.variant_scope.as_deref()) {
        Ok(value) => value,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::repair_session_links(client, scope) {
        Ok(report) => match serde_json::to_value(report) {
            Ok(value) => json_ok(value),
            Err(error) => json_err(error.to_string(), StatusCode::INTERNAL_SERVER_ERROR),
        },
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

// ---------------------------------------------------------------------------
// 旧版关联导入（issue #58）
// ---------------------------------------------------------------------------

/// GET /api/session-links/legacy-import —— 首次检测（只读，不写任何文件）。
///
/// `client` 缺省按 `workbuddy` 处理：提示条在应用启动时就会问一次，不该因为漏传参数
/// 反复报错；显式传其它客户端由 core 拒绝（本轮只支持 WorkBuddy）。
pub(crate) async fn api_legacy_link_import_status(
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let raw = query
        .get("client")
        .map(String::as_str)
        .unwrap_or(DEFAULT_SESSION_CLIENT);
    let client = match session_groups::SessionClient::parse(raw) {
        Ok(client) => client,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::legacy_import_status(client) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

/// POST /api/session-links/legacy-import/preview —— 四类分类 + 汇总（只读）。
pub(crate) async fn api_legacy_link_import_preview(
    body: Result<Json<LegacyLinkImportScopeRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let client = match session_groups::SessionClient::parse(&request.client) {
        Ok(client) => client,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::legacy_import_preview(client) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

/// POST /api/session-links/legacy-import/apply —— 用户确认后两阶段提交落盘。
///
/// `importUnrecoverable` 决定是否连「历史进度不可恢复」的组一起导入（成员关系照旧保留）。
pub(crate) async fn api_legacy_link_import_apply(
    body: Result<Json<LegacyLinkImportApplyRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let client = match session_groups::SessionClient::parse(&request.client) {
        Ok(client) => client,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::legacy_import_apply(client, request.import_unrecoverable) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

/// POST /api/session-links/legacy-import/dismiss —— 记下「稍后再看」。
pub(crate) async fn api_legacy_link_import_dismiss(
    body: Result<Json<LegacyLinkImportScopeRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(body) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let client = match session_groups::SessionClient::parse(&request.client) {
        Ok(client) => client,
        Err(error) => return json_err(error, StatusCode::BAD_REQUEST),
    };
    match session_groups::legacy_import_dismiss(client) {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error, StatusCode::BAD_REQUEST),
    }
}

// ---------------------------------------------------------------------------
// 签到 / 保活
// ---------------------------------------------------------------------------
