//! 上一代工具关联数据的**只读识别**：目录定位、旧主表 / 旧基线解析、旧摘要算法。
//!
//! 这一段刻意只做「读 + 认」，不写任何东西：检测结果只用于在界面上提示「发现了旧数据」，
//! 是否导入必须由用户确认后再走 [`super::apply`]。
//!
//! ## 为什么不能把旧文件当新版读
//!
//! 两侧主表都写 `version = 1`，但正文归一化规则**不同**（两处口径各自独立演进）：
//!
//! | 要素 | 上一代 | 当前 |
//! | --- | --- | --- |
//! | 会话 id 占位符 | `__wb_switch_session_id__` | `__wb_shift_session_id__` |
//! | 总摘要域前缀 | `wb-switch-lines-v1` | `workbuddy-shift-lines-v1` |
//!
//! 于是同一份正文在两侧得到的行摘要（只要该行出现过本副本 id）与总摘要**必然不同**：
//! 直接按新版 `load_baseline` 读旧基线会因 `is_self_consistent()` 失败而返回 `None`——
//! 「历史进度不可验证」。所以导入必须做两件事：
//!
//! 1. 用**旧算法**校验旧基线自洽（证明基线文件本身没坏）；
//! 2. 拿**真实成员正文**作证据：旧基线的行摘要必须是有序前缀，再按当前归一化规则
//!    从同一批物理行重算新摘要（见 [`super::preview`]）。
//!
//! 旧版名称只在本文件出现（目录名、占位符、域前缀），属于 AGENTS.md 第 7 节的
//! 「只读识别 / 兼容转换」最小范围，已在 `scripts/check-structure.mjs` 的
//! `LEGACY_NAME_EXCEPTIONS` 登记。

use super::super::link_store::LinkGroup;
use super::super::{line_digest_of, to_hex};
use crate::modules::session::SessionPaths;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// 上一代工具的默认数据目录名（相对家目录）。
pub(super) const LEGACY_STORE_DIR_NAME: &str = ".wb-switch";
/// 上一代工具覆盖家目录的环境变量名（它当时就认这个变量，用户换了位置也能认回来）。
pub(super) const LEGACY_HOME_ENV: &str = "WB_SWITCH_HOME";
/// 旧版关联存储目录名（三个宿主各一份 `*_session_links.json`，与当前命名一致）。
pub(super) const LEGACY_WORKBUDDY_STORE: &str = "session_links.json";
const LEGACY_VSCODE_STORE: &str = "vscode_session_links.json";
const LEGACY_CODEBUDDY_IDE_STORE: &str = "codebuddy_ide_session_links.json";
/// 旧版关联存储子目录（基线 / 操作日志）。
const LEGACY_LINKS_DIR: &str = "session-links";
const LEGACY_BASELINES_DIR: &str = "baselines";
/// 旧版主表 / 基线格式版本。
const LEGACY_VERSION: u32 = 1;
/// 旧版归一化时替代「本副本 sessionId」的固定标记。
const LEGACY_SESSION_ID_MARKER: &str = "__wb_switch_session_id__";
/// 旧版总摘要的域前缀（含结尾的 NUL，与旧实现逐字一致）。
const LEGACY_LINES_PREFIX: &[u8] = b"wb-switch-lines-v1\0";

// ---------------------------------------------------------------------------
// 目录定位
// ---------------------------------------------------------------------------

/// 上一代工具的存储根。
///
/// 两处来源按优先级取：显式环境变量（旧版自己就认它，被搬过目录的用户仍然能识别）→
/// 当前存储根的**同级**目录（`<home>/.workbuddy-shift` 的同级 `<home>/.wb-switch`）。
/// 后者让用例注入临时目录即可，不需要读真实家目录。
pub(super) fn default_legacy_root(store_root: &Path) -> PathBuf {
    if let Some(overridden) = std::env::var_os(LEGACY_HOME_ENV) {
        if !overridden.is_empty() {
            return PathBuf::from(overridden).join(LEGACY_STORE_DIR_NAME);
        }
    }
    let base = store_root.parent().unwrap_or(store_root);
    base.join(LEGACY_STORE_DIR_NAME)
}

/// 旧版基线目录。
pub(super) fn legacy_baselines_dir(root: &Path) -> PathBuf {
    root.join(LEGACY_LINKS_DIR).join(LEGACY_BASELINES_DIR)
}

/// 旧版基线文件（引用用 [`super::super::link_store::safe_baseline_ref`] 校验后才拼）。
pub(super) fn legacy_baseline_file(root: &Path, baseline_ref: &str) -> Option<PathBuf> {
    super::super::link_store::safe_baseline_ref(baseline_ref)
        .map(|reference| legacy_baselines_dir(root).join(format!("{reference}.json")))
}

// ---------------------------------------------------------------------------
// 旧版摘要算法（与旧实现逐字一致）
// ---------------------------------------------------------------------------

/// 旧版总摘要：前缀 + 行摘要序列（算法与旧实现逐字一致，只用于校验旧基线自洽）。
pub(super) fn legacy_total_digest_of(line_digests: &[String]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(LEGACY_LINES_PREFIX);
    hasher.update((line_digests.len() as u64).to_be_bytes());
    for digest in line_digests {
        hasher.update(digest.as_bytes());
        hasher.update([0u8]);
    }
    to_hex(&hasher.finalize())
}

/// 旧版逐行归一的摘要序列（只算行摘要，不重复算总摘要）。
///
/// 规则与旧实现逐字一致：末尾换行不算记录、中间空行与非法 JSON 一律报错、
/// 行内的本副本 id 全部替换成 [`LEGACY_SESSION_ID_MARKER`]。
pub(super) fn legacy_line_digests(text: &str, own_session_id: &str) -> Result<Vec<String>, String> {
    let own = own_session_id.trim();
    if own.is_empty() {
        return Err("缺少会话 id，无法读取内容".to_string());
    }
    if text.trim().is_empty() {
        return Err("内容为空".to_string());
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    let mut digests = Vec::with_capacity(lines.len());
    for (index, raw) in lines.iter().enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.trim().is_empty() {
            return Err(format!("第 {} 行为空，内容可能不完整", index + 1));
        }
        if serde_json::from_str::<serde_json::Value>(line).is_err() {
            return Err(format!("第 {} 行的格式无法识别，内容可能不完整", index + 1));
        }
        digests.push(line_digest_of(&line.replace(own, LEGACY_SESSION_ID_MARKER)));
    }
    Ok(digests)
}

// ---------------------------------------------------------------------------
// 旧版文件结构
// ---------------------------------------------------------------------------

/// 旧版主表（字段与当前主表同构，因此直接复用 [`LinkGroup`] 系列类型）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LegacyStoreFile {
    pub version: u32,
    #[serde(default)]
    pub groups: Vec<LinkGroup>,
}

impl LegacyStoreFile {
    /// 旧主表里的成员总数。
    pub(super) fn member_count(&self) -> usize {
        self.groups.iter().map(|group| group.members.len()).sum()
    }
}

/// 旧版基线记录：字段与当前基线同构，但**自洽校验必须用旧算法**。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LegacyBaseline {
    pub version: u32,
    pub baseline_ref: String,
    #[serde(default)]
    pub normalization_version: u32,
    #[serde(default)]
    pub record_count: usize,
    #[serde(default)]
    pub total_digest: String,
    #[serde(default)]
    pub line_digests: Vec<String>,
}

impl LegacyBaseline {
    /// 旧算法自洽：版本可用、记录数对得上、总摘要能由行摘要重算出来。
    pub(super) fn is_self_consistent(&self) -> bool {
        self.version == LEGACY_VERSION
            && self.normalization_version == LEGACY_VERSION
            && self.record_count == self.line_digests.len()
            && self.total_digest == legacy_total_digest_of(&self.line_digests)
    }
}

/// 读取旧主表；文件不存在返回 `Ok(None)`，存在但读不通/解析不了返回 `Err`（附原因）。
pub(super) fn read_legacy_store(
    root: &Path,
    file_name: &str,
) -> Result<Option<LegacyStoreFile>, String> {
    let path = root.join(file_name);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("旧版关联记录无法读取：{error}")),
    };
    match serde_json::from_str::<LegacyStoreFile>(&text) {
        Ok(store) => {
            if store.version != LEGACY_VERSION {
                return Err(format!(
                    "旧版关联记录的格式版本 {} 不在识别范围内（支持 {}）",
                    store.version, LEGACY_VERSION
                ));
            }
            Ok(Some(store))
        }
        Err(_) => Err("旧版关联记录已损坏，无法识别".to_string()),
    }
}

/// 读取旧版基线；缺失/损坏/版本不符/引用非法一律 `None`（调用方按「不可恢复」处理）。
pub(super) fn read_legacy_baseline(root: &Path, baseline_ref: &str) -> Option<LegacyBaseline> {
    let path = legacy_baseline_file(root, baseline_ref)?;
    let text = std::fs::read_to_string(path).ok()?;
    let record: LegacyBaseline = serde_json::from_str(&text).ok()?;
    record.is_self_consistent().then_some(record)
}

// ---------------------------------------------------------------------------
// 导入上下文
// ---------------------------------------------------------------------------

/// 一次旧版导入要用到的全部路径：新版存储、旧版存储根、各档位的会话数据根。
///
/// 数据根显式传入（不在内部按档位解析）只有一个原因：用例必须能在临时目录里造出
/// 「成员正文」，绝不能去读用户真实的 `~/.workbuddy`。
pub struct LegacyImportContext {
    pub(crate) store: SessionPaths,
    pub(crate) legacy_root: PathBuf,
    /// 档位 → 会话数据根（`projects/**/*.jsonl` 所在目录）。
    pub(crate) data_roots: Vec<(crate::modules::variant::WbVariant, PathBuf)>,
}

impl LegacyImportContext {
    /// 生产路径：旧版根目录由 [`default_legacy_root`] 推出，数据根取各档位实际目录。
    pub fn for_store(store: SessionPaths) -> Self {
        use crate::modules::variant::WbVariant;
        let legacy_root = default_legacy_root(&store.store_root);
        let data_roots = vec![
            (WbVariant::Cn, WbVariant::Cn.data_root()),
            (WbVariant::Ai, WbVariant::Ai.data_root()),
        ];
        Self {
            store,
            legacy_root,
            data_roots,
        }
    }

    /// 注入式构造（用例专用：显式给出旧版根目录与各档位数据根）。
    #[cfg(test)]
    pub(crate) fn at(
        store: SessionPaths,
        legacy_root: PathBuf,
        data_roots: Vec<(crate::modules::variant::WbVariant, PathBuf)>,
    ) -> Self {
        Self {
            store,
            legacy_root,
            data_roots,
        }
    }

    /// 某档位的会话数据根（用例没注入该档位时为 `None`）。
    pub(super) fn data_root_of(
        &self,
        variant: crate::modules::variant::WbVariant,
    ) -> Option<&Path> {
        self.data_roots
            .iter()
            .find(|(candidate, _)| *candidate == variant)
            .map(|(_, root)| root.as_path())
    }
}

// ---------------------------------------------------------------------------
// 检测结果
// ---------------------------------------------------------------------------

/// 其它宿主命名空间的只读识别结果（**本轮不导入**，只让用户知道它们存在）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyNamespacePeek {
    /// 稳定标识：`vscodeExt` / `codebuddyIde`。
    pub namespace: String,
    /// 人类可读的宿主名（界面上直接展示）。
    pub label: String,
    pub groups: usize,
    pub members: usize,
    /// 文件在但读不通（损坏 / 版本不认识）时为 `false`。
    pub readable: bool,
}

/// 首次检测结果：只回答「有没有、有多少」，不做分类（分类在 `preview`）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyDetect {
    /// 是否发现可识别的旧版主表（WorkBuddy 命名空间）。
    pub found: bool,
    /// 旧版存储根（只用于展示与排障，界面上不做链接）。
    pub legacy_root: String,
    pub groups: usize,
    pub members: usize,
    /// 旧版基线文件数量（按 `*.json` 计，不做解析）。
    pub baseline_files: usize,
    /// 旧版主表声明的格式版本（认不出来时 `None`）。
    pub store_version: Option<u32>,
    /// 其它宿主命名空间里也发现了旧关联记录（只读识别，本轮不导入）。
    pub other_namespaces: Vec<LegacyNamespacePeek>,
    /// 上一次导入是否中断（中间态标记还在）。
    pub pending_import: bool,
    /// 用户是否已经点过「稍后再看」。
    pub notice_dismissed: bool,
}

/// 扫描旧版目录并汇总「发现了什么」；**不写任何文件**。
pub fn detect(ctx: &LegacyImportContext) -> Result<LegacyDetect, String> {
    let root = &ctx.legacy_root;
    let store = read_legacy_store(root, LEGACY_WORKBUDDY_STORE)?;
    let (groups, members, store_version) = match store.as_ref() {
        Some(store) => (
            store.groups.len(),
            store.member_count(),
            Some(store.version),
        ),
        None => (0, 0, None),
    };
    Ok(LegacyDetect {
        found: store.is_some(),
        legacy_root: root.display().to_string(),
        groups,
        members,
        baseline_files: count_json_files(&legacy_baselines_dir(root)),
        store_version,
        other_namespaces: peek_other_namespaces(root),
        pending_import: super::apply::pending_import(&ctx.store).is_some(),
        notice_dismissed: super::apply::notice_dismissed(&ctx.store),
    })
}

/// 目录下 `*.json` 数量（目录读不了按 0 处理：只是展示用）。
fn count_json_files(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .count()
}

/// 另外两个宿主的旧关联记录：只统计数量与可读性，**不进入导入流程**。
fn peek_other_namespaces(root: &Path) -> Vec<LegacyNamespacePeek> {
    [
        ("vscodeExt", "VS Code 插件", LEGACY_VSCODE_STORE),
        ("codebuddyIde", "CodeBuddy IDE", LEGACY_CODEBUDDY_IDE_STORE),
    ]
    .into_iter()
    .filter_map(|(namespace, label, file)| {
        if !root.join(file).is_file() {
            return None;
        }
        let parsed = read_legacy_store(root, file);
        let (groups, members, readable) = match parsed {
            Ok(Some(store)) => (store.groups.len(), store.member_count(), true),
            _ => (0, 0, false),
        };
        Some(LegacyNamespacePeek {
            namespace: namespace.to_string(),
            label: label.to_string(),
            groups,
            members,
            readable,
        })
    })
    .collect()
}
