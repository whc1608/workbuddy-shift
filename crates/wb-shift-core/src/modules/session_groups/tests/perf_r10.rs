// R10-01b 的**实测**证据生成器（默认 `#[ignore]`，只在手动跑时执行）。
//
// 为什么放在 `#[ignore]` 的单测里而不是脚本里：它必须走**生产同一条代码路径**
// （`read_list_snapshot` / `normalize_jsonl*` / `rewrite_ids_in_text`），脚本重写一遍就失去
// 证据价值。运行方式：
//
//   R10_SAMPLE="C:/Users/<user>/AppData/Local/Temp/wb-sample/<id>.jsonl" \
//   cargo test -p wb-shift-core --lib r10_ -- --ignored --nocapture --test-threads=1
//
// 三个用例分别产出：
// - `r10_real_sample_acceptance`：真实样本「复制 → 续聊 3 条」的 before/after 口径对照表
//   （验收 1 / 2）；
// - `r10_list_perf_evidence`：1170 成员的组在冷启动 / 热启动下 before 与 after 的耗时
//   （验收 9）；
// - `r10_cost_breakdown`：单篇正文里「解析 / 一次摘要 / 遮蔽扫描 / 第二次摘要」各占多少，
//   用来判断 1.5× 的验收线是卡在哪一步（验收 9 的超线归因）。

use std::path::{Path, PathBuf};
use std::time::Instant;

/// `edf31ff` 的列表缓存容量（改造前 `graph.rs::LIST_SNAPSHOT_CACHE_CAPACITY` 的值）。
///
/// 复刻旧实现时要连容量一起复刻：只换键不改容量，测出来的「热启动」其实是容量不足导致的
/// 空转，不能代表旧实现的真实表现。
const BEFORE_CACHE_CAPACITY: usize = 768;

/// 缺样本时给出的可操作提示（三个 `r10_*` 用例共用同一份文案，不许各写各的）。
///
/// 文案里必须同时说清三件事：**需要什么样本**、**怎么提供**、**为什么这里宁可失败也不跳过**。
const MISSING_SAMPLE_HINT: &str = "\
r10_* 证据生成器需要真实会话样本，但没有拿到可用的 R10_SAMPLE。

需要什么：一份真实 VSCode / Copilot 会话的 .jsonl。本组证据是用 41.2 MB / 17,393 行的真实会话
          产出的；r10_list_perf_evidence 至少需要能读出 R10_LINES 行（默认 60），另外两条只要
          文件可读即可。文件名必须是会话 id（真实库里就是 <sessionId>.jsonl），否则只能退回读
          首行的 sessionId，改写口径会与生产不一致。

怎么提供（值用正斜杠最稳，路径带空格时再加引号）：
      export R10_SAMPLE=C:/path/to/<sessionId>.jsonl          # Git Bash / sh
      $env:R10_SAMPLE = C:/path/to/<sessionId>.jsonl          # PowerShell
      cargo test -p wb-shift-core --lib r10_ -- --ignored --nocapture --test-threads=1

为什么直接失败而不是跳过：这 3 条带 #[ignore] 是**刻意**的 —— 它们只在有真实样本时手动跑。
          缺样本时静默 return 会让 cargo test -- --ignored 把它们报成通过，而证据一条都没产出，
          就是假绿。日常 cargo test 不受影响（#[ignore] 默认不执行，不会走到这里）。";

/// 真实样本路径：**必须**由 `R10_SAMPLE` 显式给出，缺变量或文件不存在都**硬失败**。
///
/// 两条硬约束（本轮复查定下，别再改回去）：
/// 1. **不**回退到开发机上的绝对路径。那是本机私有路径（`AGENTS.md` 第 8 节），换台机器必然
///    失效；更糟的是它在本机「碰巧存在」时会静默用上一份来路不明的样本，测出来的数字与本次
///    要验的东西无关，看上去却是绿的。
/// 2. **不**在缺样本时静默 `return`。三个 `r10_*` 都带 `#[ignore]`，静默跳过会让
///    `cargo test -- --ignored` 报「通过」，实际上什么都没跑 —— 与「硬失败」相比，前者才是
///    更难发现的问题。硬失败的写法与 `codebuddy_ide_session/tests/content.rs` 的
///    `WB_SAMPLE_PATH` 一致（`expect` / `panic` 而不是跳过）。
fn sample_path() -> PathBuf {
    let raw = std::env::var("R10_SAMPLE").unwrap_or_default();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        panic!("{}", MISSING_SAMPLE_HINT);
    }
    let path = PathBuf::from(trimmed);
    if !path.is_file() {
        panic!(
            "{}（当前 R10_SAMPLE 指向的不是可读文件：{}）",
            MISSING_SAMPLE_HINT,
            path.display()
        );
    }
    path
}

/// 样本内容必须**真的是一份 jsonl**：至少 `needed_lines` 行非空，且首行能解析成 JSON 对象。
///
/// 为什么还要这条（`sample_path` 只验「是个存在的文件」）：把 `R10_SAMPLE` 指到一份普通文本
/// （哪怕只有两行）时，`r10_list_perf_evidence` 全程没有断言，会照样打印表格并报「通过」——
/// 而记录数两边都是 0，量出来的倍数毫无意义。这类假绿比失败更难发现，所以在源头直接拦掉。
fn assert_sample_usable(text: &str, path: &Path, needed_lines: usize) {
    let lines = text.lines().filter(|line| !line.trim().is_empty()).count();
    assert!(
        lines >= needed_lines.max(1),
        "样本可用行数不足：{lines} 行 < 需要的 {} 行（R10_SAMPLE={}）。\
         r10_list_perf_evidence 按 R10_LINES 截取正文，行数不够量到的是退化场景。",
        needed_lines.max(1),
        path.display()
    );
    let first = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    let is_object = serde_json::from_str::<serde_json::Value>(first)
        .map(|value| value.is_object())
        .unwrap_or(false);
    assert!(
        is_object,
        "样本首行不是 JSON 对象（R10_SAMPLE={}）：它必须指向真实会话 .jsonl，不能是任意文本文件",
        path.display()
    );
}

/// 本会话的 id：文件名就是会话 id（真实库里 `<sessionId>.jsonl`），回退到首行 `sessionId`。
fn source_id_of(text: &str, path: &Path) -> Option<String> {
    if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
        if !stem.trim().is_empty() {
            return Some(stem.trim().to_string());
        }
    }
    let first = text.lines().next()?;
    let record: serde_json::Value = serde_json::from_str(first).ok()?;
    record
        .get("sessionId")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

/// 共同前缀长度（逐行摘要逐条相同的最长前缀）。
fn common_prefix(left: &[String], right: &[String]) -> usize {
    left.iter().zip(right).take_while(|(a, b)| a == b).count()
}

/// 验收 1 / 2 的真实样本证据：对 41.2 MB / 17,393 行的真实会话模拟「复制 → 续聊 3 条」。
#[test]
#[ignore = "手动跑的证据生成器（需要真实样本，见文件头）"]
fn r10_real_sample_acceptance() {
    // 缺样本时 `sample_path` 直接 panic：跳过会让 `--ignored` 报「通过」而什么都没产出。
    let path = sample_path();
    let text = std::fs::read_to_string(&path).expect("读真实样本");
    // 内容是普通文本时 `sample_path` 拦不住，这里补上（否则后面全是不影响判定的打印）。
    assert_sample_usable(&text, &path, 1);
    let source_id = source_id_of(&text, &path).expect("样本应能确定会话 id");
    let copy_id = "9f8e7d6c-2222-4ccc-9ddd-abcdef012345";
    // 0.7.1 / 0.7.2 的真实写路径：逐行解析、只重写「值恰好等于旧 id」的字段。
    let copy = crate::modules::rewrite::rewrite_ids_in_text(&text, &source_id, copy_id);
    let record_count = text.lines().count();
    let lines_equal = |left: &[String], right: &[String]| {
        left.iter()
            .zip(right)
            .filter(|(a, b)| a == b)
            .count()
    };

    // before：单侧口径（改造前的比较口径）。
    let before_src = normalize_jsonl(&text, &source_id).expect("样本可读");
    let before_copy = normalize_jsonl(&copy, copy_id).expect("样本可读");
    let before_equal = lines_equal(
        &before_src.comparable_line_digests,
        &before_copy.comparable_line_digests,
    );
    let before_prefix = common_prefix(
        &before_src.comparable_line_digests,
        &before_copy.comparable_line_digests,
    );

    // after：同级 id 全遮蔽 + `_meta` 键值归一。
    let ids = vec![source_id.clone(), copy_id.to_string()];
    let after_src = normalize_jsonl_masking_with_latest(&text, &source_id, &ids)
        .expect("样本可读")
        .0;
    let after_copy = normalize_jsonl_masking_with_latest(&copy, copy_id, &ids)
        .expect("样本可读")
        .0;
    let after_equal = lines_equal(
        &after_src.comparable_line_digests,
        &after_copy.comparable_line_digests,
    );
    let after_prefix = common_prefix(
        &after_src.comparable_line_digests,
        &after_copy.comparable_line_digests,
    );

    println!("样本：{} 行，来源 id {source_id}", record_count);
    println!("| 口径 | 相同行 | 共同前缀 |");
    println!("| --- | --- | --- |");
    println!("| before（单侧遮蔽，edf31ff 口径） | {before_equal} | {before_prefix} |");
    println!("| after（同级全遮蔽 + 键值归一） | {after_equal} | {after_prefix} |");

    // 续聊 3 条：副本追加三行（用副本自己的 id）。
    let mut continued = copy.clone();
    for index in 0..3 {
        continued.push_str(&format!(
            "{{\"type\":\"message\",\"role\":\"user\",\"sessionId\":\"{copy_id}\",\"timestamp\":{},\"content\":[{{\"type\":\"text\",\"text\":\"续聊 {index}\"}}]}}\n",
            1_764_000_000_000i64 + index
        ));
    }
    let before_decision = decide_sync(
        &ContentState::Ready(ContentSnapshot {
            text: copy.clone(),
            full_digest: full_digest_of(copy.as_bytes()),
            normalized: before_copy,
            latest_at: None,
            list_facts: None,
            repairs: RepairSummary::default(),
        }),
        &ContentState::Ready(ContentSnapshot {
            text: text.clone(),
            full_digest: full_digest_of(text.as_bytes()),
            normalized: before_src,
            latest_at: None,
            list_facts: None,
            repairs: RepairSummary::default(),
        }),
        &BaselineState::Missing,
    );
    let after_decision = decide_sync(
        &ContentState::Ready(ContentSnapshot {
            text: copy.clone(),
            full_digest: full_digest_of(copy.as_bytes()),
            normalized: {
                let mut normalized =
                    normalize_jsonl_masking_with_latest(&copy, copy_id, &ids).unwrap().0;
                let appended = normalize_jsonl_masking_with_latest(&continued, copy_id, &ids)
                    .unwrap()
                    .0;
                normalized.comparable_line_digests = appended.comparable_line_digests;
                normalized
            },
            latest_at: None,
            list_facts: None,
            repairs: RepairSummary::default(),
        }),
        &ContentState::Ready(ContentSnapshot {
            text: text.clone(),
            full_digest: full_digest_of(text.as_bytes()),
            normalized: after_src,
            latest_at: None,
            list_facts: None,
            repairs: RepairSummary::default(),
        }),
        &BaselineState::Missing,
    );
    println!(
        "复制（不续聊）before verdict = {:?} / after = {:?}",
        decide_sync(
            &ContentState::Ready(ContentSnapshot {
                text: copy.clone(),
                full_digest: full_digest_of(copy.as_bytes()),
                normalized: normalize_jsonl(&copy, copy_id).unwrap(),
                latest_at: None,
                list_facts: None,
                repairs: RepairSummary::default(),
            }),
            &ContentState::Ready(ContentSnapshot {
                text: text.clone(),
                full_digest: full_digest_of(text.as_bytes()),
                normalized: normalize_jsonl(&text, &source_id).unwrap(),
                latest_at: None,
                list_facts: None,
                repairs: RepairSummary::default(),
            }),
            &BaselineState::Missing,
        )
        .verdict,
        decide_sync(
            &ContentState::Ready(ContentSnapshot {
                text: copy.clone(),
                full_digest: full_digest_of(copy.as_bytes()),
                normalized: normalize_jsonl_masking_with_latest(&copy, copy_id, &ids)
                    .unwrap()
                    .0,
                latest_at: None,
                list_facts: None,
                repairs: RepairSummary::default(),
            }),
            &ContentState::Ready(ContentSnapshot {
                text: text.clone(),
                full_digest: full_digest_of(text.as_bytes()),
                normalized: normalize_jsonl_masking_with_latest(&text, &source_id, &ids)
                    .unwrap()
                    .0,
                latest_at: None,
                list_facts: None,
                repairs: RepairSummary::default(),
            }),
            &BaselineState::Missing,
        )
        .verdict
    );
    println!(
        "复制 → 续聊 3 条：before verdict = {:?}（default_checked = {}）/ after = {:?}（default_checked = {}）",
        before_decision.verdict,
        before_decision.default_checked,
        after_decision.verdict,
        after_decision.default_checked
    );

    // 单篇耗时（口径见任务书方案第 7 条）。
    let started = Instant::now();
    let _ = normalize_jsonl_masking_with_latest(&text, &source_id, &ids).unwrap();
    let masking_only = started.elapsed();
    let started = Instant::now();
    let _ = normalize_jsonl(&text, &source_id).unwrap();
    let baseline = started.elapsed();
    println!(
        "单篇 17k 行：before {:.3}s / after {:.3}s（×{:.2}）",
        baseline.as_secs_f64(),
        masking_only.as_secs_f64(),
        masking_only.as_secs_f64() / baseline.as_secs_f64().max(f64::MIN_POSITIVE)
    );
}

/// 验收 9：1170 成员的组，冷启动（首次读写满）与热启动（第二次命中缓存）的 before / after 耗时。
///
/// before 直接用 `read_content_snapshot_diag`（= `edf31ff` 的读法，本卡未改动它）；
/// after 用 `read_list_snapshot`（按下标走列表缓存）。两者都读同一批文件，机器状态一致。
#[test]
#[ignore = "手动跑的耗时证据生成器（需要真实样本，见文件头）"]
fn r10_list_perf_evidence() {
    // 缺样本时 `sample_path` 直接 panic：跳过会让 `--ignored` 报「通过」而什么都没产出。
    let sample = sample_path();
    let text = std::fs::read_to_string(&sample).expect("读真实样本");
    let source_id = source_id_of(&text, &sample).expect("样本应能确定会话 id");
    let line_limit: usize = std::env::var("R10_LINES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(60);
    // 本用例唯一的硬门槛：正文行数必须够 `R10_LINES`，且样本确实是 jsonl。没有它时，
    // 一份两行的普通文本也能打印出一张表并报「通过」（记录数 0 / 0），纯属假绿。
    assert_sample_usable(&text, &sample, line_limit);
    let member_total: usize = std::env::var("R10_MEMBERS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1170);
    let body: String = {
        let mut out = String::new();
        for line in text.lines().take(line_limit) {
            out.push_str(line);
            out.push('\n');
        }
        out
    };
    let member_bytes = body.len();

    let dir = std::env::temp_dir().join(format!(
        "wb_shift_r10_perf_{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).expect("建临时目录");

    // 1170 个成员，4 个一组（≈ 287 组 + 余数），贴近 #49 的规模。
    let group_size = 4usize;
    let group_total = member_total.div_ceil(group_size);
    let mut groups: Vec<Vec<(String, PathBuf)>> = Vec::with_capacity(group_total);
    for group_index in 0..group_total {
        let mut members = Vec::with_capacity(group_size);
        for slot in 0..group_size {
            let index = group_index * group_size + slot;
            if index >= member_total {
                break;
            }
            let session_id = format!("00000000-0000-4000-8000-{index:012x}");
            let path = dir.join(format!("{session_id}.jsonl"));
            // 脏副本形态：正文用自己的 id，`_meta.baggage` 残留组内第一个成员的 id。
            let residue = format!("00000000-0000-4000-8000-{:012x}", group_index * group_size);
            let mut content = body
                .replace(&source_id, &session_id)
                .replace(&format!("codebuddy.session_id={session_id}"), &format!("codebuddy.session_id={residue}"));
            if content.is_empty() {
                content = body.clone();
            }
            std::fs::write(&path, &content).expect("写样本");
            members.push((session_id, path));
        }
        groups.push(members);
    }
    println!(
        "组：{} 组 / {} 成员；每份正文 {} 行 / {} 字节；合计 {} MB",
        groups.len(),
        groups.iter().map(Vec::len).sum::<usize>(),
        line_limit,
        member_bytes,
        (member_bytes * member_total) / (1024 * 1024)
    );

    // ---- before（`edf31ff` 的代码路径）----
    // 复刻改造前的 `read_list_snapshot`：单侧口径读全文 → 算列表 facts → 填 768 容量的缓存。
    // 「读全文 + 算 facts + 填缓存」三件事都必须算进去，否则拿「只读不算」的旧路径当基线，
    // 会把本次改动比成假的 2 倍（对照口径必须对称）。
    let before_cache: session_link::BoundedCache<session_link::ContentStamp, ContentState> =
        session_link::BoundedCache::with_capacity(BEFORE_CACHE_CAPACITY);
    let old_round = |count_misses: bool| -> (usize, usize) {
        let mut records = 0usize;
        let mut misses = 0usize;
        for members in &groups {
            for (session_id, path) in members {
                let stamp = session_link::stamp_content(path, session_id);
                if count_misses {
                    match before_cache.get(&stamp) {
                        Some(ContentState::Ready(snapshot)) => {
                            records += snapshot.normalized.record_count;
                            continue;
                        }
                        _ => misses += 1,
                    }
                }
                let (state, _) = read_content_snapshot_diag(path, session_id, ReadPolicy::Strict);
                if let ContentState::Ready(snapshot) = &state {
                    records += snapshot.normalized.record_count;
                    // 旧实现的列表缓存就是靠这两步把 facts 算出来的。
                    let _ = std::hint::black_box(super::graph::excerpt_of(&state));
                    let _ = std::hint::black_box(super::graph::content_preview(&state));
                }
                before_cache.insert(stamp, state);
            }
        }
        (records, misses)
    };
    let started = Instant::now();
    let (before_bytes, _) = old_round(false);
    let before_cold = started.elapsed();
    let started = Instant::now();
    let (_, before_hot_misses) = old_round(true);
    let before_warm = started.elapsed();

    // after 冷启动：列表缓存为空（新键）→ 每个成员都真读 + 算两套口径。
    let masks: Vec<crate::modules::session_link::GroupMask> = groups
        .iter()
        .map(|members| {
            let rows: Vec<(&str, &str)> = members
                .iter()
                .map(|(id, _)| (id.as_str(), "active"))
                .collect();
            let group = crate::modules::session_link::LinkGroup {
                id: "g".to_string(),
                variant: crate::modules::variant::WbVariant::Cn,
                created_at: 1,
                members: rows
                    .iter()
                    .map(|(id, _)| crate::modules::session_link::LinkMember {
                        member_id: format!("m-{id}"),
                        account_id: None,
                        uid: "uid".to_string(),
                        session_id: (*id).to_string(),
                        variant: None,
                        state: crate::modules::session_link::MemberState::Active,
                        linked_at: 1,
                        last_synced_at: None,
                    })
                    .collect(),
                pair_bases: Vec::new(),
            };
            crate::modules::session_link::GroupMask::of(&group)
        })
        .collect();
    let started = Instant::now();
    let mut after_bytes = 0usize;
    for (group_index, members) in groups.iter().enumerate() {
        for (session_id, path) in members {
            let snapshot = super::graph::read_list_snapshot(path, session_id, &masks[group_index]);
            if let ContentState::Ready(snapshot) = &snapshot.state {
                after_bytes += snapshot.normalized.record_count;
            }
        }
    }
    let after_cold = started.elapsed();

    // after 热启动：同一批键再读一遍，必须全部命中缓存。
    // 同时数一次「真读次数」：命中时 `read_list_snapshot` 不会读文件，因此真读次数为 0 才
    // 说明缓存真的热了（容量 < 成员数时会看到持续未命中）。
    let reads_before_hot = session_link::real_read_count();
    let started = Instant::now();
    for (group_index, members) in groups.iter().enumerate() {
        for (session_id, path) in members {
            let _ = super::graph::read_list_snapshot(path, session_id, &masks[group_index]);
        }
    }
    let after_warm = started.elapsed();
    let after_hot_misses = session_link::real_read_count().saturating_sub(reads_before_hot);

    println!("| 场景 | before ms | after ms | 倍数 |");
    println!("| --- | --- | --- | --- |");
    println!(
        "| 冷启动（首次列表，{} 成员） | {:.1} | {:.1} | ×{:.2} |",
        member_total,
        before_cold.as_secs_f64() * 1000.0,
        after_cold.as_secs_f64() * 1000.0,
        after_cold.as_secs_f64() / before_cold.as_secs_f64().max(f64::MIN_POSITIVE)
    );
    println!(
        "| 热启动（第二次打开） | {:.1} | {:.1} | ×{:.2} |",
        before_warm.as_secs_f64() * 1000.0,
        after_warm.as_secs_f64() * 1000.0,
        after_warm.as_secs_f64() / before_warm.as_secs_f64().max(f64::MIN_POSITIVE)
    );
    println!(
        "热启动未命中：before {before_hot_misses} / after {after_hot_misses}（总成员 {member_total}）"
    );
    println!("记录数校验：before {before_bytes} / after {after_bytes}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 验收 9 的超线归因：把「解析 / 一次摘要 / 遮蔽扫描 / 第二次摘要」拆开计时。
///
/// 只用于解释数字来源，不参与任何判定；同一台机器、同一份真实样本、同一进程连续跑，
/// 相对比例才是要看的东西（绝对值随机器变化）。
#[test]
#[ignore = "手动跑的耗时归因（需要真实样本，见文件头）"]
fn r10_cost_breakdown() {
    // 缺样本时 `sample_path` 直接 panic：跳过会让 `--ignored` 报「通过」而什么都没产出。
    let sample = sample_path();
    let text = std::fs::read_to_string(&sample).expect("读真实样本");
    // 内容不是 jsonl 时在源头失败：本用例的断言是「口径之间一致」，退化样本能自洽地骗过它们。
    assert_sample_usable(&text, &sample, 1);
    let source_id = source_id_of(&text, &sample).expect("样本应能确定会话 id");
    let copy_id = "9f8e7d6c-2222-4ccc-9ddd-abcdef012345";
    // 脏副本（0.7.1 精确改写）：baggage 里的源 id 原样残留 → 比较口径必须多算一次摘要。
    let dirty = crate::modules::rewrite::rewrite_ids_in_text(&text, &source_id, copy_id);
    let ids = vec![source_id.clone(), copy_id.to_string()];
    let lines: Vec<&str> = text.lines().collect();
    let total_bytes: usize = lines.iter().map(|line| line.len()).sum();

    // 只做一次逐行摘要（= 存储口径的哈希成本）。
    let started = Instant::now();
    let mut sink = 0usize;
    for line in &lines {
        sink += std::hint::black_box(session_link::line_digest_of(line)).len();
    }
    let hash_once = started.elapsed();

    // 只做逐行解析（建整棵树，比生产用的 TimestampProbe 贵，仅作量级参照）。
    let started = Instant::now();
    for line in &lines {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
            sink += std::hint::black_box(value.as_object().map(|object| object.len()).unwrap_or(0));
        }
    }
    let parse_full = started.elapsed();

    // 生产口径 A：单侧遮蔽（= edf31ff 的读法）。
    let started = Instant::now();
    let storage = session_link::normalize_jsonl(&text, &source_id).expect("样本可读");
    let baseline = started.elapsed();

    // 生产口径 B：同级全遮蔽（本卡），来源侧没有残留 → 不应付第二次摘要。
    let started = Instant::now();
    let masked = session_link::normalize_jsonl_masking_with_latest(&text, &source_id, &ids)
        .expect("样本可读")
        .0;
    let masked_source = started.elapsed();

    // 生产口径 B'：脏副本，每行都带残留 → 每行都要第二次摘要。
    let started = Instant::now();
    let masked_dirty = session_link::normalize_jsonl_masking_with_latest(&dirty, copy_id, &ids)
        .expect("样本可读")
        .0;
    let masked_copy = started.elapsed();

    assert_eq!(storage.record_count, masked.record_count);
    assert_eq!(
        storage.line_digests, masked.line_digests,
        "存储口径必须逐字不变"
    );
    // 脏副本的存储口径**应当**与来源不同：baggage 里残留的源 id 没被存储口径遮蔽，
    // 这正是「比较口径必须另算一套」的原因（等价性由下一行断言）。
    assert_eq!(
        storage.record_count,
        masked_dirty.record_count,
        "脏副本的记录数不该变"
    );
    assert_eq!(
        masked.comparable_line_digests, masked_dirty.comparable_line_digests,
        "来源与脏副本的比较口径必须一致"
    );

    let ms = |duration: std::time::Duration| duration.as_secs_f64() * 1000.0;
    let per_line = |duration: std::time::Duration| ms(duration) * 1000.0 / lines.len() as f64;
    println!(
        "样本 {} 行 / {:.1} MB（哑计算 {sink} 字节）",
        lines.len(),
        total_bytes as f64 / (1024.0 * 1024.0)
    );
    println!("| 步骤 | ms | 每行 us |");
    println!("| --- | --- | --- |");
    println!(
        "| 逐行摘要一次（纯哈希） | {:.1} | {:.2} |",
        ms(hash_once),
        per_line(hash_once)
    );
    println!(
        "| 逐行解析（Value 整树，参照值） | {:.1} | {:.2} |",
        ms(parse_full),
        per_line(parse_full)
    );
    println!(
        "| 生产口径 A：单侧遮蔽 | {:.1} | {:.2} |",
        ms(baseline),
        per_line(baseline)
    );
    println!(
        "| 生产口径 B：同级全遮蔽（来源，无残留） | {:.1} | {:.2} |",
        ms(masked_source),
        per_line(masked_source)
    );
    println!(
        "| 生产口径 B2：同级全遮蔽（脏副本，每行残留） | {:.1} | {:.2} |",
        ms(masked_copy),
        per_line(masked_copy)
    );
    println!(
        "倍数：B/A = x{:.2}（来源侧）/ B2/A = x{:.2}（副本侧）",
        masked_source.as_secs_f64() / baseline.as_secs_f64().max(f64::MIN_POSITIVE),
        masked_copy.as_secs_f64() / baseline.as_secs_f64().max(f64::MIN_POSITIVE)
    );

    // 遮蔽扫描本身有多贵：三种候选实现的同口径对比（纯扫描，不含摘要）。
    let scan_variants: [ScanVariant; 3] = [
        ("候选判定 + 完整 UUID 校验", scan_with_verify),
        ("只做 2 字节便宜前置（不校验）", scan_cheap_only),
        ("5 个固定位置预筛 + 完整校验", scan_with_five_checks),
    ];
    println!("| 扫描实现 | ms | MB/s |");
    println!("| --- | --- | --- |");
    for (label, scan) in scan_variants {
        let started = Instant::now();
        let mut hits = 0usize;
        for line in &lines {
            hits += std::hint::black_box(scan(line));
        }
        let elapsed = started.elapsed();
        println!(
            "| {label}（命中 {hits}） | {:.1} | {:.0} |",
            ms(elapsed),
            total_bytes as f64 / (1024.0 * 1024.0) / elapsed.as_secs_f64().max(f64::MIN_POSITIVE)
        );
    }
}

/// 扫描实现对比用的一行签名（名字 + 扫描函数）。
type ScanVariant = (&'static str, fn(&str) -> usize);

/// 扫描实现对比用：便宜前置 + 完整 UUID 校验（= 生产实现的做法）。
fn scan_with_verify(line: &str) -> usize {
    let bytes = line.as_bytes();
    let mut cursor = 0usize;
    let mut hits = 0usize;
    while cursor + 36 <= bytes.len() {
        if bytes[cursor].is_ascii_hexdigit() && bytes[cursor + 8] == b'-' && uuid_shaped(&bytes[cursor..cursor + 36]) {
            hits += 1;
        }
        cursor += 1;
    }
    hits
}

/// 扫描实现对比用：只做两字节便宜前置，不做 36 字节校验。
fn scan_cheap_only(line: &str) -> usize {
    let bytes = line.as_bytes();
    let mut cursor = 0usize;
    let mut hits = 0usize;
    while cursor + 36 <= bytes.len() {
        if bytes[cursor].is_ascii_hexdigit() && bytes[cursor + 8] == b'-' {
            hits += 1;
        }
        cursor += 1;
    }
    hits
}

/// 扫描实现对比用：先查 4 个固定连字符位置，再校验整段。
fn scan_with_five_checks(line: &str) -> usize {
    let bytes = line.as_bytes();
    let mut cursor = 0usize;
    let mut hits = 0usize;
    while cursor + 36 <= bytes.len() {
        if bytes[cursor].is_ascii_hexdigit()
            && bytes[cursor + 8] == b'-'
            && bytes[cursor + 13] == b'-'
            && bytes[cursor + 18] == b'-'
            && bytes[cursor + 23] == b'-'
            && uuid_shaped(&bytes[cursor..cursor + 36])
        {
            hits += 1;
        }
        cursor += 1;
    }
    hits
}

/// 36 字节是否是 UUID 形状。
fn uuid_shaped(bytes: &[u8]) -> bool {
    bytes.iter().enumerate().all(|(index, byte)| {
        if matches!(index, 8 | 13 | 18 | 23) {
            *byte == b'-'
        } else {
            byte.is_ascii_hexdigit()
        }
    })
}
