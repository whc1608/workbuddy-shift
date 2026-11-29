// 新版会话库「内容级」内核的单测：真复制（生成新 id）与增量追加。
//
// 全部走 `*_in` 注入版本：临时库 + 临时正文根，不读写真实 `~/.codebuddy`。

use crate::modules::codebuddy_ide_session::content::{
    append_body_in, copy_conversation_in, id_shape_of, read_content_in, IdShape,
};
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
