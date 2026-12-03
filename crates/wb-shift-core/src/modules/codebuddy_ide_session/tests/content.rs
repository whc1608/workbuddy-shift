// 新版会话库「内容级」内核的单测：真复制（生成新 id）与增量追加。
//
// 全部走 `*_in` 注入版本：临时库 + 临时正文根，不读写真实 `~/.codebuddy`。

use crate::modules::codebuddy_ide_session::content::{
    append_body_in, copy_conversation_in, id_shape_of, read_content_in, IdShape,
};
use crate::modules::rewrite::{rewrite_ids_in_line, rewrite_ids_in_text};
use crate::modules::session_link::ContentState;

const CONTENT_SRC_UID: &str = "a6efe09f-9093-4606-90c2-c69a4dc696e9";
const CONTENT_DST_UID: &str = "536d52a9-394e-4e32-9213-d39a58da4d64";
const SRC_ID: &str = "e94de824-372c-4a60-a1aa-b67a59e36f2e";
const NEW_ID: &str = "11111111-2222-3333-4444-555555555555";

fn content_temp_root(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!(
        "wb-shift-content-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

/// 一条最小可用的会话正文：两行，`sessionId` 贯穿。
fn body_text(session_id: &str) -> String {
    format!(
        "{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"text\",\"text\":\"你好\"}}],\"sessionId\":\"{session_id}\",\"timestamp\":1000}}\n\
         {{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"在\"}}],\"sessionId\":\"{session_id}\",\"timestamp\":2000,\"status\":\"completed\"}}\n"
    )
}

fn seed(db: &std::path::Path, projects: &std::path::Path) -> PathBuf {
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.execute_batch(&format!(
        // 列集合对齐真实库（实测 27 列）：客户端靠 workspace_key / status / runtime_session_id
        // 这些列建索引，缺任何一列都会让副本「行在、列表里看不到」。
        "CREATE TABLE conversations (
            id TEXT PRIMARY KEY, user_id TEXT NOT NULL, workspace TEXT NOT NULL,
            display_cwd TEXT, workspace_key TEXT, workspace_uri TEXT, workspace_authority TEXT,
            workspace_display_name TEXT, type TEXT NOT NULL DEFAULT 'craft',
            title TEXT NOT NULL DEFAULT '', custom_title TEXT,
            created_at INTEGER, last_message_at INTEGER, pinned INTEGER DEFAULT 0,
            pinned_at INTEGER, deleted_at INTEGER, archived_at INTEGER,
            status TEXT NOT NULL DEFAULT 'Pending', is_playground INTEGER DEFAULT 0,
            revision INTEGER DEFAULT 0, updated_by TEXT, runtime_provider TEXT,
            runtime_session_id TEXT, fork_source_id TEXT, fork_source_request_id TEXT,
            discovery_empty INTEGER DEFAULT 0);
         INSERT INTO conversations
           (id, user_id, workspace, workspace_key, workspace_uri, workspace_display_name,
            type, title, created_at, last_message_at, status, revision, updated_by,
            runtime_provider, runtime_session_id)
         VALUES ('{SRC_ID}', '{CONTENT_SRC_UID}', 'f:/proj', 'uri-v1:file:///F%3A/proj',
                 'file:///F%3A/proj', 'proj', 'craft', '来源会话', 1000, 2000,
                 'Completed', 425, 'ide', 'cbc', '{SRC_ID}');"
    ))
    .unwrap();
    let dir = projects.join("f-proj");
    std::fs::create_dir_all(&dir).unwrap();
    let body = dir.join(format!("{SRC_ID}.jsonl"));
    std::fs::write(&body, body_text(SRC_ID)).unwrap();
    body
}

#[test]
fn copy_creates_new_session_and_keeps_source() {
    let root = content_temp_root("copy");
    let db = root.join("codebuddy.db");
    let projects = root.join("projects");
    let source_body = seed(&db, &projects);

    let done = copy_conversation_in(&db, &projects, SRC_ID, CONTENT_DST_UID, NEW_ID, "copy normalize")
        .expect("复制应当成功");
    assert_eq!(done.new_id, NEW_ID);

    // 源会话必须原样保留：正文与行都没变（真复制的核心语义）。
    assert_eq!(
        std::fs::read_to_string(&source_body).unwrap(),
        body_text(SRC_ID)
    );
    let conn = rusqlite::Connection::open(&db).unwrap();
    let owner: String = conn
        .query_row(
            "SELECT user_id FROM conversations WHERE id = ?1",
            [SRC_ID],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(owner, CONTENT_SRC_UID);

    // 副本行属于目标账号，正文写在同目录的新文件里且换了 id。
    let new_owner: String = conn
        .query_row(
            "SELECT user_id FROM conversations WHERE id = ?1",
            [NEW_ID],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(new_owner, CONTENT_DST_UID);
    let copied = std::fs::read_to_string(projects.join("f-proj").join(format!("{NEW_ID}.jsonl")))
        .unwrap();
    assert!(copied.contains(NEW_ID));
    assert!(!copied.contains(SRC_ID), "副本正文不该残留来源 id");
    // 正文可被内核读回并通过完整性校验。
    assert!(matches!(
        read_content_in(&projects, NEW_ID),
        ContentState::Ready(_)
    ));

    // 副本行必须继承「客户端用来建索引与分桶」的列：只插 id/时间会让会话在 IDE 里不可见。
    let (workspace_key, status, runtime_session, workspace, title): (
        String,
        String,
        String,
        String,
        String,
    ) = conn
        .query_row(
            "SELECT COALESCE(workspace_key, ''), COALESCE(status, ''),                     COALESCE(runtime_session_id, ''), COALESCE(workspace, ''),                     COALESCE(title, '')              FROM conversations WHERE id = ?1",
            [NEW_ID],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(workspace_key, "uri-v1:file:///F%3A/proj");
    assert_eq!(workspace, "f:/proj");
    assert_eq!(title, "来源会话");
    // 修订号与运行时会话 id 指向副本自己：不继承源的 425，否则客户端会当成同一会话的另一版本。
    assert_eq!(runtime_session, NEW_ID);
    assert!(
        !status.is_empty(),
        "status 不该是空串（副本按新建处理）"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn copy_refuses_existing_target_body_and_bad_ids() {
    let root = content_temp_root("copy-guard");
    let db = root.join("codebuddy.db");
    let projects = root.join("projects");
    seed(&db, &projects);
    // 先占住目标 id 的正文文件：复制必须停下，而不是覆盖别人的文件。
    std::fs::write(
        projects.join("f-proj").join(format!("{NEW_ID}.jsonl")),
        body_text(NEW_ID),
    )
    .unwrap();
    let error = copy_conversation_in(&db, &projects, SRC_ID, CONTENT_DST_UID, NEW_ID, "copy")
        .expect_err("目标正文已存在时必须拒绝");
    assert!(error.contains("已存在同名正文"), "{error}");

    let error = copy_conversation_in(&db, &projects, SRC_ID, "../bad", NEW_ID, "copy")
        .expect_err("非法目标 uid 必须拒绝");
    assert!(error.contains("uid 非法"), "{error}");

    let error = copy_conversation_in(&db, &projects, SRC_ID, CONTENT_DST_UID, "bad id!", "copy")
        .expect_err("非法新 id 必须拒绝");
    assert!(error.contains("id 非法"), "{error}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn copy_fails_when_source_body_missing() {
    let root = content_temp_root("copy-missing");
    let db = root.join("codebuddy.db");
    let projects = root.join("projects");
    let body = seed(&db, &projects);
    std::fs::remove_file(&body).unwrap();
    let error = copy_conversation_in(&db, &projects, SRC_ID, CONTENT_DST_UID, NEW_ID, "copy")
        .expect_err("来源正文缺失时必须拒绝");
    assert!(error.contains("正文缺失"), "{error}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn append_adds_records_and_resets_body_state() {
    let root = content_temp_root("append");
    let db = root.join("codebuddy.db");
    let projects = root.join("projects");
    seed(&db, &projects);
    let target = projects.join("f-proj").join(format!("{NEW_ID}.jsonl"));
    std::fs::write(&target, body_text(NEW_ID)).unwrap();

    let appended = vec![format!(
        "{{\"type\":\"message\",\"role\":\"user\",\"content\":[],\"sessionId\":\"{NEW_ID}\",\"timestamp\":3000}}"
    )];
    let written = append_body_in(&projects, NEW_ID, &appended).expect("追加应当成功");
    assert_eq!(written, 1);
    let text = std::fs::read_to_string(&target).unwrap();
    assert!(text.contains("3000"), "新记录必须落盘");
    // 追加后仍可读回：说明行数与摘要自检都过了。
    match read_content_in(&projects, NEW_ID) {
        ContentState::Ready(snapshot) => assert_eq!(snapshot.normalized.record_count, 3),
        other => panic!("正文应当可读：{other:?}"),
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn id_shape_follows_source_format() {
    // 库里两种形态并存：32 位 hex 与 UUID，复制必须保持同形。
    assert_eq!(id_shape_of("17519285dfa64a76a6a9a5a66cc88c7e"), IdShape::Hex32);
    assert_eq!(id_shape_of(SRC_ID), IdShape::Uuid);
    assert_eq!(id_shape_of("weird"), IdShape::Other);
    assert_eq!(IdShape::Hex32.new_id().len(), 32);
    assert_eq!(IdShape::Uuid.new_id().len(), 36);
}

// ---------------------------------------------------------------------------
// 正文 id 改写：逐行精确等值替换（不是整串 `.replace()`）
//
// 真复制（`copied_body_text`）、覆盖同步（`db_sync` 的 Overwrite）、快进同步
// （`db_sync::tail_after_prefix`）现在共用 `crate::modules::rewrite` 的
// `rewrite_ids_in_text` / `rewrite_ids_in_line`（WorkBuddy 会话通道的复制 / 同步也用它）。
// 下面四组用例守住它的四条边界。
// ---------------------------------------------------------------------------

const OTHER_ID: &str = "77777777-8888-9999-aaaa-bbbbbbbbbbbb";

/// 只是**包含**该 id 的用户内容必须逐字保留：用户贴过的日志 / JSON 里出现会话 id 字面量，
/// 复制后不能被静默改写成新 id（摘要把 id 归一成占位符，写后自检抓不到这类破坏）。
#[test]
fn substring_mentions_of_the_id_are_left_intact() {
    let user_text = format!("见会话 {SRC_ID}-backup 与 {SRC_ID}x");
    let line = format!(
        r#"{{"type":"message","role":"user","content":[{{"type":"text","text":"{user_text}"}}],"sessionId":"{SRC_ID}","timestamp":1000}}"#
    );

    let rewritten = rewrite_ids_in_line(&line, SRC_ID, NEW_ID);

    assert!(
        rewritten.contains(&user_text),
        "用户内容里的子串必须逐字保留：{rewritten}"
    );
    // 只有 `sessionId` 那一个字段被改写。
    assert_eq!(rewritten.matches(NEW_ID).count(), 1, "{rewritten}");
    assert_eq!(rewritten.matches(SRC_ID).count(), 2, "{rewritten}");

    // 整篇里「只有子串、没有字段值」的行同样一个字节都不动。
    let only_mention = format!(
        r#"{{"type":"log","payload":"见会话 {SRC_ID}-backup"}}"#
    );
    assert_eq!(rewrite_ids_in_line(&only_mention, SRC_ID, NEW_ID), only_mention);
}

/// 值**恰好等于**来源 id 的字段（含嵌套、含自引用的 `parentSessionId`）必须改写；
/// 别的不相干 id 原样保留（与 `normalize_jsonl` 的「只替换本副本自己的 id」同口径）。
#[test]
fn exact_id_values_are_rewritten_but_other_ids_are_kept() {
    let line = format!(
        r#"{{"sessionId":"{SRC_ID}","meta":{{"parentSessionId":"{SRC_ID}","list":["{SRC_ID}","{OTHER_ID}"]}},"sibling":"{OTHER_ID}"}}"#
    );

    let rewritten = rewrite_ids_in_line(&line, SRC_ID, NEW_ID);

    assert_eq!(
        rewritten,
        format!(
            r#"{{"sessionId":"{NEW_ID}","meta":{{"parentSessionId":"{NEW_ID}","list":["{NEW_ID}","{OTHER_ID}"]}},"sibling":"{OTHER_ID}"}}"#
        ),
        "命中处必须改写、其它 id 必须原样保留"
    );
}

/// 没命中就不重新序列化：键序、空格、数字写法、转义全部保持原字节。
///
/// 这条是「不要整篇重新序列化」的硬约束——重新序列化会把 `1.0` 写成 `1.0`、把键序改成
/// BTreeMap 序、把 `\u00e9` 解码成 `é`，diff 里全是与本次改写无关的变化。
#[test]
fn lines_without_the_id_are_returned_byte_identical() {
    // 刻意写成「非字母序键 + 多余空格 + 1.0 + \u 转义」的形态。
    let line = r#"{ "zeta" : "v\u00e9", "alpha":1.0,"nested":{"b":[1,2,{"c":null}]} }"#;

    assert_eq!(rewrite_ids_in_line(line, SRC_ID, NEW_ID), line);

    let text = format!("{line}\n{line}\n");
    assert_eq!(
        rewrite_ids_in_text(&text, SRC_ID, NEW_ID),
        text,
        "整篇没命中时连行都不该被重新拼装"
    );
}

/// 坏行（半截 / 非 JSON）原样保留，其余行照常改写：改写绝不能把一行坏数据扩散成整篇损坏。
#[test]
fn broken_lines_survive_the_rewrite_untouched() {
    let good = format!(r#"{{"sessionId":"{SRC_ID}","text":"ok"}}"#);
    // 半截 JSON：含 id，但解析不出来。
    let broken = format!(r#"{{"sessionId":"{SRC_ID}","text":"半截"#);
    let text = format!("{good}\n{broken}\n{good}\n");

    let out = rewrite_ids_in_text(&text, SRC_ID, NEW_ID);
    let lines: Vec<&str> = out.split('\n').collect();

    assert_eq!(lines.len(), 4, "行数必须不变：{out}");
    assert_eq!(
        lines[0],
        format!(r#"{{"sessionId":"{NEW_ID}","text":"ok"}}"#)
    );
    assert_eq!(lines[1], broken, "半截行必须一个字节都不动");
    assert_eq!(
        lines[2],
        format!(r#"{{"sessionId":"{NEW_ID}","text":"ok"}}"#)
    );
    assert_eq!(lines[3], "", "末尾换行必须保留");
}

/// 行结构本身是内容身份的一部分：`\r\n`、单个 `\n` 与「末行没有换行」都原样带回去。
#[test]
fn line_endings_and_trailing_newline_are_preserved() {
    let good = format!(r#"{{"sessionId":"{SRC_ID}"}}"#);
    let body = format!("{good}\r\n{good}\n{good}");

    let out = rewrite_ids_in_text(&body, SRC_ID, NEW_ID);

    assert_eq!(out.matches("\r\n").count(), 1, "CRLF 不得被吃掉");
    assert_eq!(out.matches('\n').count(), 2);
    assert!(
        out.ends_with(&format!(r#"{{"sessionId":"{NEW_ID}"}}"#),
        ),
        "末行原本没有换行，改写后也不该多出来：{out}"
    );
}

/// 端到端（真复制的生产路径）：用户消息里贴了本会话 id 的子串 → 复制后逐字保留，
/// 而 `sessionId` 字段被换成新 id。
#[test]
fn copy_keeps_user_content_that_merely_mentions_the_id() {
    let root = content_temp_root("rewrite-e2e");
    let db = root.join("codebuddy.db");
    let projects = root.join("projects");
    seed(&db, &projects);

    let user_text = format!("见会话 {SRC_ID}-backup 与 {SRC_ID}x");
    let body = format!(
        "{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"text\",\"text\":\"{user_text}\"}}],\"sessionId\":\"{SRC_ID}\",\"timestamp\":1000}}\n\
         {{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"收到\"}}],\"sessionId\":\"{SRC_ID}\",\"timestamp\":2000,\"status\":\"completed\"}}\n"
    );
    let source_body = projects.join("f-proj").join(format!("{SRC_ID}.jsonl"));
    std::fs::write(&source_body, &body).unwrap();

    copy_conversation_in(&db, &projects, SRC_ID, CONTENT_DST_UID, NEW_ID, "copy")
        .expect("复制应当成功");

    let copied = std::fs::read_to_string(
        projects
            .join("f-proj")
            .join(format!("{NEW_ID}.jsonl")),
    )
    .expect("副本正文必须存在");

    assert!(
        copied.contains(&user_text),
        "用户贴的会话 id 字面量必须逐字保留：{copied}"
    );
    for line in copied.lines() {
        let parsed: serde_json::Value = serde_json::from_str(line).expect("每行仍是合法 JSON");
        assert_eq!(parsed["sessionId"], serde_json::json!(NEW_ID));
    }
    // 源正文一个字节都没动（真复制的核心语义）。
    assert_eq!(std::fs::read_to_string(&source_body).unwrap(), body);

    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------
// R10-01a：`_meta` 定向子串改写（issue #46）
//
// 客户端每条记录都带 `$._meta.baggage`，里面以**子串**形式写着
// `codebuddy.session_id=<本会话 id>`。只做精确等值改写时它被漏掉，副本残留来源 id；
// 读侧归一化只遮蔽「本副本自己的 id」，于是摘要在两侧永久不同——所有关联会话都被判
// 「双方都有更新」。下面四组用例分别守住：链路收敛、用户内容不被越界改写、校验失败
// 的退路、以及真实样本上的差异率。
// ---------------------------------------------------------------------------

/// 遥测串里的另一个 32 位请求 id：不该被改写（把它当成会话 id 的会写错）。
const META_REQUEST_ID: &str = "0123456789abcdef0123456789abcdef";

/// 一条带 `_meta.baggage` 的正文：与客户端真实形态一致（顶层 `_meta`，baggage 内是子串）。
fn body_with_meta(session_id: &str, user_text: &str) -> String {
    let baggage = format!(
        "buddyId=,buddyName=,codebuddy.session_id={session_id},\
codebuddy.conversation_request_id={META_REQUEST_ID}"
    );
    format!(
        "{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"text\",\"text\":\"{user_text}\"}}],\"sessionId\":\"{session_id}\",\"timestamp\":1000,\"_meta\":{{\"traceparent\":\"00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01\",\"baggage\":\"{baggage}\"}}}}\n\
{{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"在\"}}],\"sessionId\":\"{session_id}\",\"timestamp\":2000,\"status\":\"completed\",\"_meta\":{{\"baggage\":\"{baggage}\"}}}}\n"
    )
}

/// **接线级用例（R10-01a 最关键的一条）**：走完整复制路径 → 两侧判定必须 `Identical`。
///
/// 现有用例只测 `rewrite_ids_in_line` 纯函数，测不到「复制 → 归一化读取 → 判定」这条链路，
/// 这正是 #41 的 `_meta` 缺陷能带 bug 发版的直接原因。
#[test]
fn copy_rewrites_meta_baggage_so_sync_decision_is_identical() {
    let root = content_temp_root("r10-meta-identical");
    let db = root.join("codebuddy.db");
    let projects = root.join("projects");
    seed(&db, &projects);
    let source_body = projects.join("f-proj").join(format!("{SRC_ID}.jsonl"));
    std::fs::write(&source_body, body_with_meta(SRC_ID, "你好")).unwrap();

    copy_conversation_in(&db, &projects, SRC_ID, CONTENT_DST_UID, NEW_ID, "copy")
        .expect("复制应当成功");

    let copied = std::fs::read_to_string(projects.join("f-proj").join(format!("{NEW_ID}.jsonl")))
        .expect("副本正文必须存在");
    assert!(
        !copied.contains(SRC_ID),
        "副本正文不该残留来源 id（含 `_meta.baggage`）：{copied}"
    );
    assert!(
        copied.contains(&format!("codebuddy.session_id={NEW_ID}")),
        "`_meta.baggage` 里的子串必须改写成新 id：{copied}"
    );
    assert!(
        copied.contains(&format!("codebuddy.conversation_request_id={META_REQUEST_ID}")),
        "遥测串里的其它 id 不得被改写：{copied}"
    );

    // 链路：两侧内容按各自的 id 归一化后比较，必须判「一致」。
    let source = read_content_in(&projects, SRC_ID);
    let target = read_content_in(&projects, NEW_ID);
    let decision = crate::modules::session_link::decide_sync(
        &source,
        &target,
        &crate::modules::session_link::BaselineState::Missing,
    );
    assert_eq!(
        decision.verdict,
        crate::modules::session_link::SyncVerdict::Identical,
        "复制后两侧内容必须一致：{}",
        decision.reason
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// 负向用例（守住 #41）：`$.content[].text` 里的会话 id 字面量复制后**逐字保留**。
///
/// 同一条记录既有 `_meta.baggage`（要改写）又有用户贴的 id 字面量（不能碰）：
/// `_meta` 放宽不得越界到正文。
#[test]
fn copy_keeps_id_literal_in_message_text_while_rewriting_meta_baggage() {
    let root = content_temp_root("r10-meta-user-text");
    let db = root.join("codebuddy.db");
    let projects = root.join("projects");
    seed(&db, &projects);

    let user_text = format!("见会话 {SRC_ID}-backup 与 {SRC_ID}x");
    let source_body = projects.join("f-proj").join(format!("{SRC_ID}.jsonl"));
    std::fs::write(&source_body, body_with_meta(SRC_ID, &user_text)).unwrap();

    copy_conversation_in(&db, &projects, SRC_ID, CONTENT_DST_UID, NEW_ID, "copy")
        .expect("复制应当成功");

    let copied = std::fs::read_to_string(projects.join("f-proj").join(format!("{NEW_ID}.jsonl")))
        .expect("副本正文必须存在");
    assert!(
        copied.contains(&user_text),
        "用户消息里的会话 id 字面量必须逐字保留：{copied}"
    );
    assert!(
        !copied.contains(&format!("{NEW_ID}-backup")),
        "整串替换的痕迹（把用户内容改成了新 id）：{copied}"
    );
    assert!(
        copied.contains(&format!("codebuddy.session_id={NEW_ID}")),
        "`_meta.baggage` 仍必须改写：{copied}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// 校验退路：同一字面量在**用户正文里整段出现**时，定点替换会连正文一起改 → 整行不改。
///
/// 用户把整条 `_meta.baggage` 粘进消息，于是「要替换的字面量」在行里出现两次：一次在
/// `_meta`（该改），一次在 `content[].text`（不许动）。按字面量替换分不清这两处，所以
/// 只能整行放弃。宁可留下 `_meta` 残留让用户在预览里看到，也绝不误改用户正文；且必须
/// 返回合法原文（不是半截替换结果）。
#[test]
fn meta_rewrite_leaves_the_line_untouched_when_verification_fails() {
    // 用户消息的正文**就是**那条遥测串本身：与 `_meta.baggage` 字面量完全相同。
    let baggage = format!("buddyId=,codebuddy.session_id={SRC_ID}");
    let line = format!(
        r#"{{"sessionId":"{SRC_ID}","content":[{{"type":"text","text":"{baggage}"}}],"_meta":{{"baggage":"{baggage}"}}}}"#
    );
    assert_eq!(
        rewrite_ids_in_line(&line, SRC_ID, NEW_ID),
        line,
        "定点替换会同时改到用户正文，校验必须拦下并整行不改"
    );
    // 返回的仍是可解析的一行（不是半截替换结果）。
    serde_json::from_str::<serde_json::Value>(&rewrite_ids_in_line(&line, SRC_ID, NEW_ID))
        .expect("退路必须返回合法原文");
}

/// 键名不参与改写：id 恰好被当成对象的键时，只改右边的值（键名逐字保留）。
///
/// 键名与值用的是同一个字面量，按字面量替换会两边一起改；靠「后面紧跟 `:` 即为键」把它
/// 区分开——JSON 文法里值后面不可能出现冒号，所以这是判定而不是猜测。
#[test]
fn id_used_as_object_key_is_kept_while_its_value_is_rewritten() {
    let line = format!(r#"{{"{SRC_ID}":{{"sessionId":"{SRC_ID}"}}}}"#);

    assert_eq!(
        rewrite_ids_in_line(&line, SRC_ID, NEW_ID),
        format!(r#"{{"{SRC_ID}":{{"sessionId":"{NEW_ID}"}}}}"#),
        "键名必须保留、值必须改写"
    );
}

/// `_meta` 的置位沿嵌套对象与数组传递：客户端把元数据套在数组里也不能漏。
#[test]
fn meta_scope_propagates_through_arrays_and_nested_objects() {
    let line = format!(
        r#"{{"sessionId":"{SRC_ID}","_meta":{{"incompleteNormalized":["{SRC_ID}-tail",{{"baggage":"sid={SRC_ID}"}}]}},"body":["{SRC_ID}-in-body"]}}"#
    );

    assert_eq!(
        rewrite_ids_in_line(&line, SRC_ID, NEW_ID),
        format!(
            r#"{{"sessionId":"{NEW_ID}","_meta":{{"incompleteNormalized":["{NEW_ID}-tail",{{"baggage":"sid={NEW_ID}"}}]}},"body":["{SRC_ID}-in-body"]}}"#
        ),
        "`_meta` 子树内（含数组、嵌套对象）改写；子树外的同形子串必须逐字保留"
    );
}

/// 新 id 里含旧 id（`abc` → `abc-def`）时不得改两次。
///
/// 这条守着「一趟递归判定两条规则」的选择：先跑整值、再在结果上跑子串，会把第一遍写进去
/// 的 `abc-def` 再匹配一次变成 `abc-def-def`，而期望值也跟着算错，校验救不回来。
#[test]
fn new_id_containing_the_old_id_is_not_rewritten_twice() {
    let line = r#"{"sessionId":"abc","_meta":{"baggage":"codebuddy.session_id=abc"}}"#;

    assert_eq!(
        rewrite_ids_in_line(line, "abc", "abc-def"),
        r#"{"sessionId":"abc-def","_meta":{"baggage":"codebuddy.session_id=abc-def"}}"#
    );
}

/// 0.7.1 的写侧谓词原样复刻（只重写「值恰好等于旧 id」的字段）：用来复现 before 差异率。
fn legacy_rewrite_ids_in_line(line: &str, old_id: &str, new_id: &str) -> String {
    if old_id.is_empty() || old_id == new_id || !line.contains(old_id) {
        return line.to_string();
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
        return line.to_string();
    };
    let mut rewritten = value.clone();
    let map = std::collections::BTreeMap::from([(old_id.to_string(), new_id.to_string())]);
    crate::modules::vscode_session::replace_exact_ids(&mut rewritten, &map);
    if rewritten == value {
        return line.to_string();
    }
    let needle = serde_json::to_string(old_id).unwrap();
    let replacement = serde_json::to_string(new_id).unwrap();
    let candidate = line.replace(&needle, &replacement);
    if candidate != line {
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&candidate) {
            if parsed == rewritten {
                return candidate;
            }
        }
    }
    rewritten.to_string()
}

/// 单行归一化摘要（读侧口径）：按 `own` 遮蔽本副本 id 后取行摘要。
fn single_line_digest(line: &str, own_session_id: &str) -> Option<String> {
    crate::modules::session_link::normalize_jsonl(line, own_session_id)
        .ok()
        .and_then(|normalized| normalized.line_digests.into_iter().next())
}

/// 真实样本差异率（R10-01a 验收第 3 条）。
///
/// 对每行模拟「复制（改写）→ 两侧各自归一化取摘要」：
/// before = 0.7.1 的精确等值谓词，after = 加上 `_meta` 子树子串；
/// 期望 before ≈ 97.5%、after ≤ 1%。样本路径取环境变量 `WB_SAMPLE_PATH`。
#[test]
#[ignore = "需要 WB_SAMPLE_PATH 指向真实正文样本（41MB），验收时手动跑"]
fn r10_sample_meta_rewrite_diff_rate() {
    let path = std::env::var("WB_SAMPLE_PATH").expect("缺少 WB_SAMPLE_PATH 环境变量");
    // 指到目录 / 不存在的路径 / 普通文本时都要**硬失败**，而且要说清是样本不对：
    // 否则普通文本会让 `total == 0`，差异率算成 0%，看着像「after 很干净」的假绿。
    assert!(
        std::path::Path::new(&path).is_file(),
        "WB_SAMPLE_PATH 必须指向一份真实正文 .jsonl 文件，当前是：{path}"
    );
    let text = std::fs::read_to_string(&path).expect("样本正文不可读");
    assert!(
        text.lines()
            .any(|line| line.trim_start().starts_with('{')),
        "样本不是 jsonl（没有任何一行以 {{ 开头）：{path}"
    );
    let own_id = std::path::Path::new(&path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .expect("样本文件名必须是会话 id");
    let new_id = "11111111-2222-3333-4444-555555555555";
    assert_ne!(own_id, new_id, "新 id 不能与样本 id 相同");

    let mut total = 0usize;
    let mut skipped = 0usize;
    let mut before_diff = 0usize;
    let mut after_diff = 0usize;
    for line in text.lines() {
        if line.trim().is_empty() {
            skipped += 1;
            continue;
        }
        let Some(source_digest) = single_line_digest(line, &own_id) else {
            skipped += 1;
            continue;
        };
        total += 1;
        let legacy = legacy_rewrite_ids_in_line(line, &own_id, new_id);
        let current = rewrite_ids_in_line(line, &own_id, new_id);
        match single_line_digest(&legacy, new_id) {
            Some(digest) if digest == source_digest => {}
            _ => before_diff += 1,
        }
        match single_line_digest(&current, new_id) {
            Some(digest) if digest == source_digest => {}
            _ => after_diff += 1,
        }
    }

    let before_rate = before_diff as f64 * 100.0 / total.max(1) as f64;
    let after_rate = after_diff as f64 * 100.0 / total.max(1) as f64;
    println!("样本: {path}");
    println!("参与比较的行: {total}（跳过 {skipped} 行）");
    println!("before（仅精确等值）差异: {before_diff} 行 / {before_rate:.2}%");
    println!("after（含 `_meta` 子串）差异: {after_diff} 行 / {after_rate:.2}%");

    assert!(
        before_rate > 90.0,
        "before 必须复现「几乎每行都不同」的现场，实测 {before_rate:.2}%"
    );
    assert!(
        after_rate <= 1.0,
        "after 必须把差异率压到 1% 以内，实测 {after_rate:.2}%"
    );
}
