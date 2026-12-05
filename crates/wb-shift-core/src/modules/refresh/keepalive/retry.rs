//! 保留因凭据锁忙或暂时失败而待重试的账号，只用于下一轮调度。

use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::modules::{account::variant_of, locks};

use super::policy::last_renewed_at;
use crate::modules::refresh::account_identity;

#[derive(Clone, Default)]
pub(super) struct PendingRetries(HashMap<(&'static str, String), Option<i64>>);

static PREVIOUS: Mutex<Option<(PathBuf, PendingRetries)>> = Mutex::new(None);

impl PendingRetries {
    pub(super) fn for_root(root: &Path) -> Self {
        // 只是可重建的排序缓存，轮次源数据仍从账号库读。
        locks::recover(&PREVIOUS)
            .as_ref()
            .filter(|(saved_root, _)| saved_root == root)
            .map_or_else(Self::default, |(_, retries)| retries.clone())
    }

    pub(super) fn replace(self, root: PathBuf) {
        // 替换上一轮的完整缓存，旧值或中毒不影响账号数据。
        *locks::recover(&PREVIOUS) = Some((root, self));
    }

    pub(super) fn contains(&self, account: &Value) -> bool {
        account_identity(account).is_some_and(|id| {
            self.0.get(&(variant_of(account).as_str(), id)) == Some(&last_renewed_at(account))
        })
    }

    pub(super) fn add(&mut self, account: &Value, renewed_at: Option<i64>) {
        if let Some(id) = account_identity(account) {
            self.0
                .insert((variant_of(account).as_str(), id), renewed_at);
        }
    }
}
