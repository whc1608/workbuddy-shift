//! 配对基线数据模型、持久化与读取状态。

use super::super::content::{
    is_ordered_prefix, total_digest_of, NormalizedContent, NORMALIZATION_VERSION,
};
use super::store::{find_pair_base, LinkGroup, PairBase};
use crate::modules::config::now_ms;
use crate::modules::session::SessionPaths;
use crate::modules::session_backup;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 配对基线记录格式版本。
pub const BASELINE_VERSION: u32 = 1;
/// 基线记录本体：有序归一化行摘要 + 总摘要 + 记录数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaselineRecord {
    pub version: u32,
    pub baseline_ref: String,
    pub normalization_version: u32,
    pub created_at: i64,
    pub record_count: usize,
    pub total_digest: String,
    pub line_digests: Vec<String>,
}

impl BaselineRecord {
    /// 记录自洽性：版本、记录数、总摘要都能从行摘要重算出来。
    pub fn is_self_consistent(&self) -> bool {
        self.version == BASELINE_VERSION
            && self.record_count == self.line_digests.len()
            && self.total_digest == total_digest_of(&self.line_digests)
    }
}

// ---------------------------------------------------------------------------

/// 基线引用允许的最大长度（UUID 是 36；留足余量，同时挡住超长垃圾输入）。
const BASELINE_REF_MAX_LEN: usize = 128;

/// 校验基线引用能否安全地拼进基线目录。
///
/// 引用来自**存储里的字符串**（`PairBase::baseline_ref`），而它可能来自旧版数据导入或
/// 手工编辑的 JSON：`"../../accounts"` 这类值一旦直接 `join`，读写都会落到基线目录之外。
/// 只有 `[A-Za-z0-9._-]`、非空、不以 `.` 开头、长度受限的引用才认——本工具生成的一律是
/// UUID 形式，收紧不会影响任何既有数据（`load_baseline` 对非法引用返回 `None`，
/// `save_baseline` 直接拒绝，都不猜）。
pub fn safe_baseline_ref(reference: &str) -> Option<&str> {
    let trimmed = reference.trim();
    if trimmed.is_empty() || trimmed.len() > BASELINE_REF_MAX_LEN {
        return None;
    }
    if trimmed.starts_with('.') {
        return None;
    }
    let ok = trimmed
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
    ok.then_some(trimmed)
}

/// 基线文件路径；引用非法（可能越界）时返回 `None`，调用方必须按「不可用」处理。
fn baseline_file(paths: &SessionPaths, baseline_ref: &str) -> Option<PathBuf> {
    safe_baseline_ref(baseline_ref)
        .map(|reference| paths.baselines_dir().join(format!("{reference}.json")))
}

/// 写入配对基线文件（内容自洽；同一 ref 覆盖写等价）。
pub fn save_baseline(
    paths: &SessionPaths,
    baseline_ref: &str,
    normalized: &NormalizedContent,
) -> Result<BaselineRecord, String> {
    let record = BaselineRecord {
        version: BASELINE_VERSION,
        baseline_ref: baseline_ref.to_string(),
        normalization_version: NORMALIZATION_VERSION,
        created_at: now_ms(),
        record_count: normalized.record_count,
        total_digest: normalized.total_digest.clone(),
        line_digests: normalized.line_digests.clone(),
    };
    if !record.is_self_consistent() {
        return Err("上次同步的记录内容不一致，无法保存".to_string());
    }
    let Some(path) = baseline_file(paths, baseline_ref) else {
        return Err("上次同步的记录引用不合法，已拒绝写入".to_string());
    };
    std::fs::create_dir_all(paths.baselines_dir()).map_err(|error| error.to_string())?;
    let content = serde_json::to_string_pretty(&record).map_err(|error| error.to_string())?;
    // 基线属于业务完成门禁：必须走会话专用持久化写（design §4）。
    session_backup::durable_write_str(&path, &content).map_err(|error| error.to_string())?;
    Ok(record)
}

/// 读取配对基线；缺失/损坏/版本不符/归一化版本不符/引用非法一律视为不可验证（None）。
pub fn load_baseline(paths: &SessionPaths, baseline_ref: &str) -> Option<BaselineRecord> {
    let path = baseline_file(paths, baseline_ref)?;
    let text = std::fs::read_to_string(path).ok()?;
    let record: BaselineRecord = serde_json::from_str(&text).ok()?;
    if !record.is_self_consistent() || record.normalization_version != NORMALIZATION_VERSION {
        return None;
    }
    Some(record)
}

/// 由来源内容向新成员继承配对基线：要求来源内容有序前缀包含该基线，否则不推断。
///
/// 例：A/B 已有基线 X，来源 A 的当前内容以 X 为前缀，则新成员 C 可建立 B/C = X 的
/// 共同基线（C 的内容 = A 的当前内容）。无法证明包含关系时不建立。
pub fn inheritable_baseline(
    paths: &SessionPaths,
    pair: &PairBase,
    source_line_digests: &[String],
) -> Option<BaselineRecord> {
    if pair.normalization_version != NORMALIZATION_VERSION {
        return None;
    }
    let record = load_baseline(paths, &pair.baseline_ref)?;
    if !is_ordered_prefix(&record.line_digests, source_line_digests) {
        return None;
    }
    Some(record)
}

/// 读取某个成员对的共同基线状态（供判定使用，见 [`BaselineState`]）。
///
/// 归一化版本不符、文件缺失或损坏都返回 [`BaselineState::Unverifiable`]——
/// 不能与「从未建立过基线」混为一谈，两者都不允许快进。
///
/// 每次都**真正**读文件：一次性调用（预览、执行前复核）用它；列表里成百上千次读取
/// 同一对基线的情形用 [`load_pair_baseline_cached`]。
pub fn load_pair_baseline(
    paths: &SessionPaths,
    group: &LinkGroup,
    member_a: &str,
    member_b: &str,
) -> BaselineState {
    match find_pair_base(group, member_a, member_b) {
        None => BaselineState::Missing,
        Some(pair) => match version_state(pair) {
            Some(state) => state,
            None => match load_baseline(paths, &pair.baseline_ref) {
                Some(record) => BaselineState::Ready(record),
                None => unreadable_state(),
            },
        },
    }
}

/// [`load_pair_baseline`] 的备忘版本：同一次组载荷装配内，同一份基线文件只解析一次。
///
/// 为什么需要：列表的组矩阵是 `active × active`，一对成员被正反各查一次，而多个成员对
/// 常常共享同一份基线文件（本机真实库 259 组 6118 次查询只对应 1085 份文件，5.6 倍重复）。
/// 每一份基线要 `read_to_string` + serde + 逐行 SHA256 自洽校验，单份平均 120 KB。
///
/// 备忘由调用方持有（见 [`BaselineMemo`]），生命周期只到一次组载荷装配结束，
/// **不是**进程级缓存：这样「写完基线后立刻读到新值」由作用域天然保证（写路径都在
/// 装配之外），不会把旧基线留在内存里让下一次判定误判成「可安全同步」。
pub fn load_pair_baseline_cached(
    paths: &SessionPaths,
    group: &LinkGroup,
    member_a: &str,
    member_b: &str,
    memo: &mut BaselineMemo,
) -> BaselineState {
    match find_pair_base(group, member_a, member_b) {
        None => BaselineState::Missing,
        Some(pair) => memo.state_of(paths, pair),
    }
}

/// 归一化版本不符时的不可验证状态（`None` = 版本可用，可以继续读文件）。
fn version_state(pair: &PairBase) -> Option<BaselineState> {
    (pair.normalization_version != NORMALIZATION_VERSION).then(|| {
        BaselineState::Unverifiable(format!(
            "记录格式版本 {} 不受支持（当前 {}）",
            pair.normalization_version, NORMALIZATION_VERSION
        ))
    })
}

/// 有基线引用但文件读不出来（缺失 / 损坏 / 归一化版本不符）时的统一状态。
fn unreadable_state() -> BaselineState {
    BaselineState::Unverifiable("上次同步的记录缺失或已损坏".to_string())
}

// ---------------------------------------------------------------------------
// 基线读取备忘

/// 备忘的条目上限：一组成员的成员对数量有限（本机最大 26 份），留一倍余量。
const MEMO_MAX_ENTRIES: usize = 64;
/// 备忘的字节上限：单份基线平均 120 KB，16 MB 可装下任何一组，且保证内存不随组数增长。
const MEMO_MAX_BYTES: usize = 16 * 1024 * 1024;

/// 基线文件身份：缓存键的全部要素，一次 `metadata` 即可拿到。
///
/// 三者任一变化即视为另一个条目：`save_baseline` 走 `durable_write_str`（临时文件 +
/// 原子替换），长度与 mtime 必然前进。行摘要是定长的，若只认长度，同一会话行数不变的
/// 一次重写就会撞上旧条目——所以 mtime 必须进键。mtime 读不出来时干脆不缓存（见
/// [`stamp_of`]），宁可多读一次也不猜。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BaselineStamp {
    path: PathBuf,
    len: u64,
    mtime_ns: i128,
}

/// 文件身份探测；读不出来（不存在 / 权限 / 没有 mtime）时返回 `None`，该次读取不进缓存。
fn stamp_of(path: &Path) -> Option<BaselineStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    let mtime_ns = modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos() as i128;
    Some(BaselineStamp {
        path: path.to_path_buf(),
        len: meta.len(),
        mtime_ns,
    })
}

/// 一次组载荷装配内的基线备忘（容量与字节数都有上限，见 [`MEMO_MAX_ENTRIES`] /
/// [`MEMO_MAX_BYTES`]）。
///
/// 只缓存的条目是**已经通过自洽校验**的 [`BaselineState::Ready`]：不可验证的状态
/// （缺失 / 损坏 / 版本不符）不缓存，理由与 `content.rs` 的指纹缓存一致——文件可能马上
/// 出现或被修复，缓存一个「读不出来」的结论没有收益，只会让下一次装配多一次未命中。
///
/// 条目里只有行摘要（判定唯一需要的部分），没有正文；上限按字节数兜底，因此一个异常大
/// 的组也不会把内存顶上去——超预算的条目直接不缓存，读到的结果照常返回。
#[derive(Default)]
pub struct BaselineMemo {
    entries: HashMap<BaselineStamp, BaselineState>,
    /// 已占用的字节数（按行摘要估：每条 64 字节正文 + `String` 头部）。
    bytes: usize,
    /// 真正的文件读取次数（用例断言「同一份文件只读一次」；生产不读）。
    #[cfg(test)]
    reads: usize,
}

impl BaselineMemo {
    pub fn new() -> Self {
        Self::default()
    }

    /// 真正的文件读取次数（只用于用例）
    #[cfg(test)]
    pub fn reads(&self) -> usize {
        self.reads
    }

    /// 当前条目数与占用字节数（只用于用例）
    #[cfg(test)]
    pub fn usage(&self) -> (usize, usize) {
        (self.entries.len(), self.bytes)
    }

    /// 读取（或命中）某个成员对的基线状态。
    fn state_of(&mut self, paths: &SessionPaths, pair: &PairBase) -> BaselineState {
        if let Some(state) = version_state(pair) {
            return state;
        }
        let Some(path) = baseline_file(paths, &pair.baseline_ref) else {
            // 引用非法 = 永远读不到（也不允许写）：按不可验证处理，不去碰目录外的路径。
            return BaselineState::Unverifiable("上次同步的记录引用不合法".to_string());
        };
        // 读前身份：命中就直接返回，连文件都不打开。
        let before = stamp_of(&path);
        if let Some(stamp) = before.as_ref() {
            if let Some(hit) = self.entries.get(stamp) {
                return hit.clone();
            }
        }
        #[cfg(test)]
        {
            self.reads += 1;
        }
        let state = match load_baseline(paths, &pair.baseline_ref) {
            Some(record) => BaselineState::Ready(record),
            None => unreadable_state(),
        };
        // 只有「读到的内容确实对应读前的身份」才进缓存：读期间被改写的记录不能挂在旧键上
        // （挂上去就等于在下次判定里把旧摘要当成最新基线）。
        if let (BaselineState::Ready(record), Some(before)) = (&state, before) {
            if stamp_of(&path).as_ref() == Some(&before) {
                self.store(before, record);
            }
        }
        state
    }

    /// 写入备忘并维持字节 / 条目上限；超预算的条目不写（不是淘汰，避免抖动）。
    fn store(&mut self, stamp: BaselineStamp, record: &BaselineRecord) {
        let size = record
            .line_digests
            .iter()
            .map(|digest| digest.len() + std::mem::size_of::<String>())
            .sum::<usize>();
        if self.entries.len() >= MEMO_MAX_ENTRIES || self.bytes + size > MEMO_MAX_BYTES {
            return;
        }
        self.bytes += size;
        self.entries
            .insert(stamp, BaselineState::Ready(record.clone()));
    }
}

// ---------------------------------------------------------------------------

/// 配对共同基线的可用状态。
///
/// 这是判定输入的一部分（不含 IO），调用方负责先读文件再传进来，
/// [`crate::modules::session_link::decide_sync`] 因此是纯函数：同样的输入必然得到同样的判定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaselineState {
    /// 可验证的共同基线：文件自洽且归一化版本一致。
    Ready(BaselineRecord),
    /// 该成员对从未建立过基线。
    Missing,
    /// 有基线引用但内容不可验证（文件缺失/损坏/归一化版本不符）。
    Unverifiable(String),
}

impl BaselineState {
    pub fn ready(&self) -> Option<&BaselineRecord> {
        match self {
            BaselineState::Ready(record) => Some(record),
            _ => None,
        }
    }

    /// 不可验证时的说明；[`BaselineState::Ready`] 返回 None。
    pub fn unusable_reason(&self) -> Option<String> {
        match self {
            BaselineState::Ready(_) => None,
            BaselineState::Missing => Some("找不到双方上次一致的内容，暂时无法同步".to_string()),
            BaselineState::Unverifiable(reason) => {
                Some(format!("上次一致的内容不可用（{reason}），暂时无法同步"))
            }
        }
    }
}
