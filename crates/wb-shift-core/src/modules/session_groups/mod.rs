//! Client-scoped session group directory and explicit-member operations.
//!
//! This module is the group-management boundary used by Tauri and WebUI. It reads the
//! existing namespace stores and delegates every write to the client-specific session
//! kernels; it never resolves an operation source from a client's active login state.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::modules::session::{SessionPaths, SyncSelection};
use crate::modules::session_link::{
    ContentState, LinkGroup, LinkMember, MemberState, StoreState, SyncVerdict,
};
use crate::modules::vscode_session::{
    CopyItem, SessionStoreSpec, CODEBUDDY_IDE_STORE, JETBRAINS_STORE, VSCODE_STORE,
};
use crate::modules::{
    account, codebuddy_ide_session, codebuddy_ide_session_sync, jetbrains, process, session,
    session_link, variant::WbVariant, vscode_ext, vscode_session, vscode_session_sync,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionClient {
    Workbuddy,
    CodebuddyIde,
    VscodeExt,
    Jetbrains,
}

impl SessionClient {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "workbuddy" => Ok(Self::Workbuddy),
            "codebuddyIde" => Ok(Self::CodebuddyIde),
            "vscodeExt" => Ok(Self::VscodeExt),
            "jetbrains" => Ok(Self::Jetbrains),
            _ => Err("不支持的会话客户端".to_string()),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Workbuddy => "workbuddy",
            Self::CodebuddyIde => "codebuddyIde",
            Self::VscodeExt => "vscodeExt",
            Self::Jetbrains => "jetbrains",
        }
    }

    fn store_paths(self) -> SessionPaths {
        match self {
            Self::Workbuddy => SessionPaths::for_variant(WbVariant::Cn),
            Self::CodebuddyIde => SessionPaths::for_codebuddy_ide(),
            Self::VscodeExt => SessionPaths::for_vscode_ext(),
            Self::Jetbrains => SessionPaths::for_jetbrains(),
        }
    }

    fn data_root(self) -> Option<PathBuf> {
        match self {
            Self::Workbuddy => None,
            Self::CodebuddyIde => codebuddy_ide_session::ide_data_root(),
            Self::VscodeExt => vscode_session::ext_data_root(),
            Self::Jetbrains => vscode_session::store_data_root(JETBRAINS_STORE),
        }
    }

    fn store_spec(self) -> Option<SessionStoreSpec> {
        match self {
            Self::Workbuddy => None,
            Self::CodebuddyIde => Some(CODEBUDDY_IDE_STORE),
            Self::VscodeExt => Some(VSCODE_STORE),
            Self::Jetbrains => Some(JETBRAINS_STORE),
        }
    }

    /// 是否「编辑器插件型」客户端：会话行在工作区索引里，写盘前需要关闭宿主进程。
    pub(super) fn is_editor_plugin(self) -> bool {
        matches!(self, Self::VscodeExt | Self::Jetbrains)
    }

    fn validate_scope(self, scope: Option<WbVariant>) -> Result<(), String> {
        match (self, scope) {
            (Self::CodebuddyIde, Some(_)) => Ok(()),
            (Self::CodebuddyIde, None) => {
                Err("CodeBuddy IDE 请求必须指定 cn 或 ai 档位".to_string())
            }
            // 其余三个客户端都不接受档位筛选（插件 / JetBrains 的存储与地区无关）。
            (_, None) => Ok(()),
            (_, Some(_)) => Err("只有 CodeBuddy IDE 支持档位筛选".to_string()),
        }
    }
}

pub fn parse_variant_scope(raw: Option<&str>) -> Result<Option<WbVariant>, String> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some("cn") => Ok(Some(WbVariant::Cn)),
        Some("ai") => Ok(Some(WbVariant::Ai)),
        Some(_) => Err("variantScope 只支持 cn 或 ai".to_string()),
    }
}

use graph::*;
use jetbrains_guard::*;
use liveness::*;
use members::*;
use sync::*;
use view::*;

mod graph;
mod jetbrains_guard;
mod legacy_import;
mod liveness;
mod maintenance;
mod members;
mod sync;
mod sync_all;
mod view;

pub use graph::{sync_safe_batch, sync_unify_batch, GroupUnifyTarget};
/// 旧版关联导入（issue #58）：一次性迁移入口，只导 WorkBuddy 命名空间。
pub use legacy_import::{
    legacy_import_apply, legacy_import_dismiss, legacy_import_preview, legacy_import_status,
};
pub use maintenance::{prune_dead_groups, repair_session_links, RepairReport};
pub use members::{
    add_member, copy_linked_sessions, delete_group, delete_groups, list_account_sessions,
    remove_member, DeleteGroupsOutcome,
};
pub use sync::{jetbrains_restart_precheck, preview_pair, sync_pair, vscode_restart_precheck};
pub use sync_all::sync_all_safe;
pub use view::{detail, list};
// 用例注入临时数据根后读组详情（断言 `summaryStatus` / `divergence`）；生产仍走 `detail`。
// 与 `session_link::real_read_count` 同形：只在测试构建里导出，避免生产构建出现未使用导入。
#[cfg(test)]
pub(crate) use view::detail_at;

/// 插件侧同步入口运行中的报错文案（`restart=false`，逐字保持既有文案）。
pub(super) const VSCODE_SYNC_RUNNING_HINT: &str =
    "检测到 VS Code 正在运行，请先完全退出后再同步会话。";

/// 插件侧「添加关联账号」运行中的报错文案（`restart=false`，逐字保持既有文案）。
pub(super) const VSCODE_ADD_MEMBER_RUNNING_HINT: &str =
    "检测到 VS Code 正在运行，请先完全退出后再添加关联账号。";

/// JetBrains 侧同步入口运行中的报错文案（`restart=false`）。
pub(super) const JETBRAINS_SYNC_RUNNING_HINT: &str =
    "检测到 JetBrains IDE（IDEA / PyCharm）正在运行，请先完全退出后再同步会话。";

/// JetBrains 侧「添加关联账号」运行中的报错文案（`restart=false`）。
pub(super) const JETBRAINS_ADD_MEMBER_RUNNING_HINT: &str =
    "检测到 JetBrains IDE（IDEA / PyCharm）正在运行，请先完全退出后再添加关联账号。";

/// CodeBuddy IDE 侧「新增关联会话」运行中的报错文案。
///
/// IDE 不参与「关闭并重开」生命周期（见 `sync::prepare_editor_window`）：运行中的 IDE 会用
/// 内存态覆盖磁盘，因此只能拒绝并要求用户先退出——与 `add_member`、`run_pair_sync` 同口径。
pub(super) const CODEBUDDY_IDE_ADD_LINKED_RUNNING_HINT: &str =
    "检测到 CodeBuddy IDE 正在运行，请先完全退出后再新增关联会话。";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::session_link::{
        decide_sync, full_digest_of, normalize_jsonl, normalize_jsonl_masking_with_latest,
        read_content_snapshot_diag, BaselineState, ContentSnapshot, ReadPolicy, RepairSummary,
        SyncMode,
    };

    include!("tests/editor.rs");
    include!("tests/ide_linked.rs");
    include!("tests/jetbrains.rs");
    include!("tests/maintenance.rs");
    include!("tests/plugin_liveness.rs");
    include!("tests/members.rs");
    include!("tests/graph.rs");
    include!("tests/sync_report_kind.rs");
    include!("tests/sync_all.rs");
    include!("tests/sync_all_edges.rs");
    include!("tests/sync_all_exec.rs");
    include!("tests/perf_r10.rs");
    include!("tests/perf_r13.rs");
}
