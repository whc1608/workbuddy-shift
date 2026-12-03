//! 旧版关联导入的宿主门面（issue #58）：解析客户端、装配路径、转成 `Value`。
//!
//! 本轮只导 WorkBuddy 命名空间。旧版给 VS Code 插件与 CodeBuddy IDE 各存了一份关联表，
//! 那两份只做**只读识别**（在预览里标注「属于其它宿主，本轮不导入」），不在这里落地：
//! 把它们混进 WorkBuddy 会让两个宿主的会话互相「配对」，比不导入危险得多。

use super::SessionClient;
use crate::modules::session::SessionPaths;
use crate::modules::session_link::legacy_import as kernel;
use crate::modules::variant::WbVariant;
use serde_json::Value;

/// 旧版导入只支持的目标。
const UNSUPPORTED_CLIENT: &str = "旧版关联记录只能导入到 WorkBuddy；其它宿主的旧关联未纳入本轮";

/// 给一次导入请求装配上下文（存储根 + 旧版根目录 + 各档位数据根）。
fn context(client: SessionClient) -> Result<kernel::LegacyImportContext, String> {
    match client {
        SessionClient::Workbuddy => Ok(kernel::LegacyImportContext::for_store(
            SessionPaths::for_variant(WbVariant::Cn),
        )),
        _ => Err(UNSUPPORTED_CLIENT.to_string()),
    }
}

fn to_value<T: serde::Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

/// 首次检测：只回答「有没有旧数据、多少组多少成员」，不写任何文件。
///
/// 界面用它决定要不要提示；提示可以被「稍后再看」关掉（`noticeDismissed`），
/// 但关掉只是不再主动提示，设置页的手动入口照旧可用。
pub fn legacy_import_status(client: SessionClient) -> Result<Value, String> {
    let ctx = context(client)?;
    to_value(kernel::detect(&ctx)?)
}

/// 分类预览：四类分组 + 汇总计数 + 待写入规模（只读）。
pub fn legacy_import_preview(client: SessionClient) -> Result<Value, String> {
    let ctx = context(client)?;
    to_value(kernel::preview(&ctx)?)
}

/// 执行导入：内部重新算一遍计划，按 `importUnrecoverable` 决定是否连
/// 「历史进度不可恢复」的组也导入（成员关系照旧保留）。
pub fn legacy_import_apply(
    client: SessionClient,
    import_unrecoverable: bool,
) -> Result<Value, String> {
    let ctx = context(client)?;
    let report = kernel::apply(
        &ctx,
        kernel::LegacyImportOptions {
            import_unrecoverable,
        },
    )?;
    to_value(report)
}

/// 「稍后再看」：只记录提示状态，不影响任何数据。
pub fn legacy_import_dismiss(client: SessionClient) -> Result<Value, String> {
    let ctx = context(client)?;
    kernel::dismiss_notice(&ctx.store)?;
    to_value(serde_json::json!({ "dismissed": true }))
}
