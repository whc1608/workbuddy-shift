//! 账号存储：账号文件读写、按 id 查找/删除与 upsert。

use super::display::*;
use super::identity::*;
use super::*;

pub(super) fn load_accounts_from_path(path: &Path) -> Vec<Value> {
    if let Ok(text) = std::fs::read_to_string(path) {
        if let Ok(Value::Array(accounts)) = serde_json::from_str::<Value>(&text) {
            return accounts;
        }
    }
    vec![]
}

pub(super) fn save_accounts_to_path(path: &Path, accounts: &[Value]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let content = serde_json::to_string_pretty(accounts).unwrap_or_default();
    atomic_write(path, &content)
}

pub(super) fn find_account_in(accounts: &[Value], account_id: &str) -> Option<Value> {
    accounts
        .iter()
        .find(|account| {
            account.get("id").and_then(Value::as_str) == Some(account_id)
                || account.get("uid").and_then(Value::as_str) == Some(account_id)
        })
        .cloned()
}

pub(super) fn delete_account_from_path(path: &Path, account_id: &str) -> Result<(), String> {
    let mut accounts = load_accounts_from_path(path);
    let before = accounts.len();
    accounts.retain(|account| account.get("id").and_then(Value::as_str) != Some(account_id));
    if accounts.len() == before {
        return Err("账号不存在".to_string());
    }
    save_accounts_to_path(path, &accounts).map_err(|error| error.to_string())
}

/// 读取账号库；文件缺失或损坏返回空列表。
pub fn load_accounts() -> Vec<Value> {
    load_accounts_from_path(&accounts_file())
}

/// 指定工具存储根下的账号库路径（会话操作等注入路径的场景用）。
pub fn accounts_file_in(store_root: &Path) -> std::path::PathBuf {
    store_root.join("accounts.json")
}

/// 读取指定账号库文件；文件缺失或损坏返回空列表。
pub fn load_accounts_at(path: &Path) -> Vec<Value> {
    load_accounts_from_path(path)
}

/// 写回账号库（原子写），保持原 JSON 数组结构。
pub fn save_accounts(accounts: &[Value]) -> std::io::Result<()> {
    save_accounts_to_path(&accounts_file(), accounts)
}

/// 写回**指定**账号库文件（原子写）。
///
/// 与 [`save_accounts`] 同一份实现（父目录自动创建 + 原子写），供「路径由调用方注入」的
/// 场景使用：原位重登（`relogin::apply_relogin_at`）的沙箱与单测必须写到临时文件，
/// 否则会踩到真实账号库。不要在别处另写一份 `serde_json::to_string_pretty` + 写文件。
pub fn save_accounts_at(path: &Path, accounts: &[Value]) -> std::io::Result<()> {
    save_accounts_to_path(path, accounts)
}

/// 按 id 或 uid 查找账号。
pub fn find_account(account_id: &str) -> Option<Value> {
    find_account_in(&load_accounts(), account_id)
}

/// 按 id 覆盖；id 缺失或未命中时按 uid 回退覆盖，仍未命中则补 id 追加。
pub fn upsert_account(updated: &Value) -> std::io::Result<()> {
    // 单测注入点：见文件末尾的 [`fail_injection`]。`#[cfg(test)]` 保证生产构建里没有这段。
    #[cfg(test)]
    if fail_injection::consume() {
        return Err(std::io::Error::other("单测注入的账号库写入失败"));
    }
    let mut accounts = load_accounts();
    upsert_account_in(&mut accounts, updated);
    save_accounts(&accounts)
}

/// 覆盖写入的内存实现：按 id 覆盖；id 缺失或未命中时回退按 uid 收敛到已有
/// 记录；仍无归属才追加，且追加前补 id。
///
/// 无 id 但有 uid 的历史记录按 uid 覆盖，并在原记录上补 id；新追加记录也补 id。
/// 两种身份都缺失的旧记录无法在此处安全关联到原行，导入入口会先生成 id。
pub(super) fn upsert_account_in(accounts: &mut Vec<Value>, updated: &Value) {
    let id = get_str(updated, "id");
    let uid = get_str(updated, "uid");
    let id_matched_index = id.as_deref().and_then(|id| {
        accounts
            .iter()
            .position(|a| get_str(a, "id").as_deref() == Some(id))
    });
    let uid_matched_index = id_matched_index
        .is_none()
        .then(|| {
            uid.as_deref().and_then(|uid| {
                accounts
                    .iter()
                    .position(|a| get_str(a, "uid").as_deref() == Some(uid))
            })
        })
        .flatten();
    let matched_index = id_matched_index.or(uid_matched_index);

    if let Some(index) = matched_index {
        let mut next = updated.clone();
        inherit_existing_variant(&accounts[index], &mut next);
        // 本地展示字段（备注 / 显示选择 / 标记）不从官方数据来：updated 缺失时保留已有值。
        // 刷新 Token 走的就是这条路径，白名单见 `LOCAL_ACCOUNT_FIELDS`（漏一个字段
        // 就会让它在刷新后被整条记录覆盖掉，R5-04 的 `mark` 即为此）。
        inherit_local_fields(&accounts[index], &mut next);
        // uid 回退时保留本地稳定 id，即使刷新对象携带了另一 id；历史脏数据
        // 的空 id 不继承，优先保留刷新对象的有效 id，否则生成新 id。
        if uid_matched_index.is_some() {
            if let Some(existing_id) = get_str(&accounts[index], "id") {
                next["id"] = Value::String(existing_id);
            }
        }
        if get_str(&next, "id").is_none() {
            next["id"] = Value::String(uuid::Uuid::new_v4().to_string());
        }
        accounts[index] = next;
        return;
    }

    let mut appended = updated.clone();
    if get_str(&appended, "id").is_none() {
        appended["id"] = Value::String(uuid::Uuid::new_v4().to_string());
    }
    accounts.push(appended);
}

/// 删除账号（按 id）。
///
/// 删除成功后清掉该账号的进程内待落盘凭据（[`crate::modules::refresh::discard_pending_credentials`]）：
/// 账号已经不在了，这条缓存既不会再被采用，也不会自己消失，只会在下次排查「这个账号到底用
/// 哪一代令牌」时多出一条无法解释的状态；不清就一直留到进程退出（上界是「每账号 1 条」，
/// `HashMap` insert 覆盖，所以不是泄漏，但仍是脏状态）。
///
/// 键的构造规则与写侧同源 —— `refresh::account_identity`：`id` 优先、回退 `uid`。因此这里
/// 必须拿**整条记录**去算键，不能只把 `account_id` 字符串传下去：删除只按 `id` 匹配，
/// 而缓存当初可能是按 `uid` 落的（记录那时还没有 `id`）。
///
/// 查记录用 `id` 精确匹配（与 [`delete_account_from_path`] 同一判据），不用 [`find_account`]
/// 的「id 或 uid」口径：后者在「A 的 uid 恰好等于 B 的 id」这条脏数据上会先命中 A，
/// 清掉的是 A 的缓存、B 的那条反而留下。
pub fn delete_account(account_id: &str) -> Result<(), String> {
    let removed = load_accounts()
        .into_iter()
        .find(|account| account.get("id").and_then(Value::as_str) == Some(account_id));
    delete_account_from_path(&accounts_file(), account_id)?;
    // 只有盘上确实删掉了才清：删除失败（账号不存在 / 写盘失败）时账号还在，
    // 缓存还得留给它下一次落盘用。
    if let Some(removed) = removed {
        crate::modules::refresh::discard_pending_credentials(&removed);
    }
    Ok(())
}

/// 导入本机当前账号（从该档位的登录态文件读取）。
pub fn import_local(variant: WbVariant) -> Result<Value, String> {
    let acc = crate::modules::auth_file::import_from_auth_file(variant)
        .ok_or("未读取到本地 WorkBuddy 登录信息")?;
    let saved = save_collected_account(acc).map_err(|e| e.to_string())?;
    Ok(account_meta(&saved))
}

/// 单测用的「下一次落盘失败」注入点（生产不编译）。
///
/// 为什么需要它：刷新成功但账号库写不进去是本轮要修的一类真实故障（磁盘满、权限、
/// 杀软占用），而它**无法**用临时目录可靠复现。把注入点收敛在 [`upsert_account`] 的
/// 唯一入口上，被测的仍是真实的「读改写 → 有界重试 → 失败反馈」链路。
///
/// 计数器是 `AtomicUsize`，用例串行使用（`refresh::tests::lock_env` 已串行化进程级
/// 环境与沙箱）；用例结束时必须调用 [`clear`] 复位，避免污染后续用例。
///
/// 位置必须在文件末尾：`clippy::items_after_test_module` 不接受「`cfg(test)` 模块之后
/// 还有生产 item」。
#[cfg(test)]
pub(crate) mod fail_injection {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static FAIL_NEXT_SAVES: AtomicUsize = AtomicUsize::new(0);

    /// 让接下来的 `count` 次 `upsert_account` 直接失败。
    pub(crate) fn fail_next_saves(count: usize) {
        FAIL_NEXT_SAVES.store(count, Ordering::SeqCst);
    }

    /// 复位注入点。
    pub(crate) fn clear() {
        FAIL_NEXT_SAVES.store(0, Ordering::SeqCst);
    }

    /// 还剩多少次注入的失败没被消费（用例据此断言「重试有界」：注入 10 次、只消费 3 次）。
    pub(crate) fn remaining() -> usize {
        FAIL_NEXT_SAVES.load(Ordering::SeqCst)
    }

    /// 消费一次注入：返回 `true` 表示本次写入应当失败。
    ///
    /// 这里刻意用 `compare_exchange` 手写递减，而不用 `fetch_update` / `try_update`：
    /// 前者自 rustc 1.99 起报 deprecated（`-D warnings` 下直接编译失败，CI 用 1.100），
    /// 后者的更名版在 MSRV 1.95 上还不存在。手写版本两边都能编，语义与
    /// `fetch_update(.., |left| left.checked_sub(1)).is_ok()` 逐字等价：
    /// 只有「读到的值 ≥ 1 且成功换成 −1」才算消费成功。
    pub(crate) fn consume() -> bool {
        let mut current = FAIL_NEXT_SAVES.load(Ordering::SeqCst);
        loop {
            if current == 0 {
                return false;
            }
            match FAIL_NEXT_SAVES.compare_exchange(
                current,
                current - 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    }
}
