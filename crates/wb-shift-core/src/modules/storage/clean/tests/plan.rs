// 由 `storage/clean/plan.rs` 的 `#[cfg(test)] mod tests { include!("tests/plan.rs"); }` 装配。
//
// 这里只放用例体：`use super::*` 由装配点提供，因此 `plan` 模块的私有导入（`Value`、
// `PathBuf`、`json!`、`remove_group_members` 等）在 `super::` 里可见；本文件不再重复引入。
use crate::modules::session::{LinkNamespace, SessionPaths};
use crate::modules::session_link::{
    load_store, validate_store, StoreState, LINK_STORE_VERSION,
};
use crate::modules::variant::WbVariant;

/// 夹具：独立临时目录，`Drop` 时整棵删除。
struct Fx(PathBuf);

impl Fx {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("wb_clean_db_{}_{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("创建临时目录");
        Self(dir)
    }

    fn links(&self) -> PathBuf {
        self.0.join("session_links.json")
    }

    fn paths(&self) -> SessionPaths {
        SessionPaths {
            store_root: self.0.clone(),
            data_root: PathBuf::new(),
            auth_file: PathBuf::new(),
            link_namespace: LinkNamespace::WorkBuddy,
        }
    }

    fn put(&self, text: &str) {
        std::fs::write(self.links(), text).expect("写入主表");
    }

    fn read(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.links()).expect("读主表"))
            .expect("主表 JSON")
    }

    /// 同目录下的 `.bak-*` 备份路径（写盘前备份的断言用）。
    fn backups(&self) -> Vec<PathBuf> {
        std::fs::read_dir(&self.0)
            .expect("读临时目录")
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.to_string_lossy().contains(".bak-"))
            .collect()
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 一份合法主表：`members` 为 `(memberId, sessionId)`，`pairs` 为成员对，组档位固定 `cn`。
fn store_text(revision: u64, members: &[(&str, &str)], pairs: &[[&str; 2]]) -> String {
    let members: Vec<Value> = members
        .iter()
        .map(|(id, session)| {
            json!({
                "memberId": id, "accountId": "acct", "uid": format!("uid-{id}"),
                "sessionId": session, "variant": "cn", "state": "active", "linkedAt": 1,
            })
        })
        .collect();
    let pairs: Vec<Value> = pairs
        .iter()
        .map(|[a, b]| {
            json!({
                "memberIds": [a, b], "baselineRef": format!("ref-{a}-{b}"),
                "normalizationVersion": 1,
            })
        })
        .collect();
    let store = json!({
        "version": LINK_STORE_VERSION, "revision": revision,
        "groups": [{
            "id": "g-1", "variant": "cn", "createdAt": 1,
            "members": members, "pairBases": pairs,
        }],
    });
    serde_json::to_string_pretty(&store).expect("序列化主表")
}

/// 删掉组里一个成员：只摘引用它的配对，其余配对与成员一律不动。
#[test]
fn removing_member_drops_only_dangling_pairs() {
    let fx = Fx::new("drop-pair");
    let original = store_text(
        3,
        &[("m-1", "sess-1"), ("m-2", "sess-2"), ("m-3", "sess-3")],
        &[["m-1", "m-2"], ["m-2", "m-3"]],
    );
    fx.put(&original);
    remove_group_members(&fx.0, WbVariant::Cn, &["sess-1".to_string()]).expect("同步关联表");
    let store = fx.read();
    let group = &store["groups"][0];
    let ids: Vec<&str> = group["members"]
        .as_array()
        .expect("成员数组")
        .iter()
        .map(|member| member["memberId"].as_str().expect("memberId"))
        .collect();
    assert_eq!(ids, vec!["m-2", "m-3"], "只摘命中的成员");
    let pairs = group["pairBases"].as_array().expect("配对数组");
    assert_eq!(pairs.len(), 1, "引用已删成员的配对必须摘除，其余保留");
    assert_eq!(pairs[0]["memberIds"], json!(["m-2", "m-3"]));
    assert_eq!(store["revision"], 4, "改写后 revision +1");
    match load_store(&fx.paths()) {
        StoreState::Ready(store) => {
            validate_store(&store).expect("摘掉失效配对后整库必须通过校验")
        }
        other => panic!("期望 Ready，实际 {other:?}"),
    }
    let backups = fx.backups();
    assert_eq!(backups.len(), 1, "写盘前必须留下同目录 .bak 备份");
    assert_eq!(
        std::fs::read_to_string(&backups[0]).expect("读备份"),
        original,
        "备份必须是写盘前的内容"
    );
}

/// 主表不可用（坏 JSON）→ 返回 Err，主表逐字节保留、不产生备份。
#[test]
fn unavailable_store_errors_and_keeps_bytes() {
    let fx = Fx::new("unavailable");
    let broken = "{\"version\":1,\"revision\":0,\"groups\":[";
    fx.put(broken);
    let error = remove_group_members(&fx.0, WbVariant::Cn, &["sess-1".to_string()])
        .expect_err("主表不可用时必须报错，不得静默");
    assert!(
        error.contains("同步记录已损坏"),
        "必须透传不可用原因：{error}"
    );
    assert_eq!(
        std::fs::read_to_string(fx.links()).expect("读主表"),
        broken,
        "主表必须原样保留"
    );
    assert!(fx.backups().is_empty(), "不可用时不得产生备份");
}

/// 锁建不起来（`locks` 位置被占成普通文件）→ 返回 Err、不 panic、不改主表。
#[test]
fn lock_unavailable_errors_without_panic() {
    let fx = Fx::new("lock-file");
    let original = store_text(3, &[("m-1", "sess-1")], &[]);
    fx.put(&original);
    std::fs::write(fx.0.join("locks"), b"occupied").expect("占用 locks 位置");
    let error = remove_group_members(&fx.0, WbVariant::Cn, &["sess-1".to_string()])
        .expect_err("锁不可用时必须报错");
    assert!(
        error.contains("同步记录暂时不可用"),
        "必须报锁不可用：{error}"
    );
    assert_eq!(
        std::fs::read_to_string(fx.links()).expect("读主表"),
        original,
        "未取到锁时不得改主表"
    );
}

/// 没有成员命中：文件缺失时不创建，文件存在时内容与 mtime 都不变。
#[test]
fn no_matching_member_leaves_store_untouched() {
    let missing = Fx::new("no-match-missing");
    remove_group_members(&missing.0, WbVariant::Cn, &["sess-x".to_string()])
        .expect("首次使用无副作用");
    assert!(!missing.links().exists(), "首次使用不得凭空创建主表");

    let fx = Fx::new("no-match");
    let original = store_text(3, &[("m-1", "sess-1")], &[]);
    fx.put(&original);
    let mtime = std::fs::metadata(fx.links())
        .expect("读主表元信息")
        .modified()
        .expect("mtime");
    remove_group_members(&fx.0, WbVariant::Cn, &["sess-x".to_string()]).expect("无命中时无副作用");
    assert_eq!(
        std::fs::read_to_string(fx.links()).expect("读主表"),
        original,
        "内容不得改写"
    );
    assert_eq!(
        std::fs::metadata(fx.links())
            .expect("读主表元信息")
            .modified()
            .expect("mtime"),
        mtime,
        "mtime 不得变化（不得空转写盘）"
    );
}

/// 跨档组夹具：组级 `variant` 是目标档 `ai`，成员 `m-cn` 属 `cn`、`m-ai` 属 `ai`。
fn cross_store_text() -> String {
    let members = [("m-cn", "sess-cn"), ("m-ai", "sess-ai")];
    let text = store_text(3, &members, &[["m-ai", "m-cn"]]);
    let mut store: Value = serde_json::from_str(&text).expect("主表 JSON");
    store["groups"][0]["variant"] = json!("ai");
    store["groups"][0]["members"][1]["variant"] = json!("ai");
    serde_json::to_string_pretty(&store).expect("序列化主表")
}
/// 跨档组成员按自身档位判定：清理 cn 档必须摘掉组内 cn 成员与失效配对。
#[test]
fn cross_variant_group_member_is_removed_by_its_own_variant() {
    let fx = Fx::new("cross-variant");
    fx.put(&cross_store_text());
    remove_group_members(&fx.0, WbVariant::Cn, &["sess-cn".to_string()]).expect("同步关联表");
    let store = fx.read();
    let members = store["groups"][0]["members"].as_array().expect("成员数组");
    assert_eq!(members.len(), 1, "cn 成员须摘除");
    assert_eq!(members[0]["memberId"], json!("m-ai"));
    assert_eq!(store["groups"][0]["pairBases"], json!([]), "配对须摘除");
}
/// 负向：命中 `session_id` 但属 ai 档的成员不得被 cn 档摘除（判据不是「命中就摘」）。
#[test]
fn cross_variant_group_keeps_member_of_other_variant() {
    let fx = Fx::new("cross-other");
    let before: Value = serde_json::from_str(&cross_store_text()).expect("主表 JSON");
    fx.put(&cross_store_text());
    remove_group_members(&fx.0, WbVariant::Cn, &["sess-ai".to_string()]).expect("无命中");
    assert_eq!(fx.read(), before, "互不相同的档位下整份主表须原样保留");
}
