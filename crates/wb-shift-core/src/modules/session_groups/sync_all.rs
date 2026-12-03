//! 跨组安全批量同步：一次确认，把所有可安全快进的副本同步完。
//!
//! 与单组 [`sync_safe_batch`] 的区别只在**编排**：逐组重算安全来源 → 只收
//! `versionStatus == "behind"` 的成员 → 全量就绪后只开一次编辑器生命周期窗口 → 顺序执行 →
//! 统一收尾重开。判定本身仍走 `resolve_pair` / `preview_resolved_pair` / `run_pair_sync`，
//! 这里不重写任何一条判据，也不替用户扩大权限。
//!
//! 存在分歧 / 无法确认来源 / 没有落后副本的组一律**整组跳过**（`skippedGroups` + `reasonCode`），
//! 不猜、也不用「覆盖」替用户决定；单个目标复核后不再属于快进范围时同样只跳过，不影响同组其它目标。
//!
//! 「没有落后副本」有两个完全不同的成因，回执必须分开说（issue #62 可见性）：
//! - `noBehind`：所有副本的状态都是**确定**的（已最新 / 已失效 / 已被替代 / 内容不存在），
//!   也就是「确实没有待同步的副本」；
//! - `unverifiable`：组内有副本的状态无法判定先后（`unknown`：缺可验证的配对基线等），
//!   本次**没有**也不能替用户判断。回执上说「已是最新」会误导人，所以单列一个原因码。

use super::*;

/// 「判不了先后」的统一文案（整组跳过与逐目标跳过**同源**：用户两处看到的解释必须一致）。
///
/// 判据没有放宽：这些副本既不会被选成同步目标，也不会被自动写入；这条文案只解释「为什么没同步」。
const UNVERIFIABLE_MESSAGE: &str = "缺少可验证的配对基线，无法自动判定先后，请打开该组人工确认";

/// 一组的准备结论：整组跳过（附原因），或「有可同步的落后副本」。
///
/// 纯数据（不读存储、不碰编辑器），因此「这个组该不该进批量、进哪些目标」可以被单测钉住。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum GroupPlan {
    /// 整组不参与本次批量：`reason_code` 与文案直接回给前端做汇总展示。
    Skip {
        /// 组标题（详情读不出时为空串：前端回退显示 `groupId`）。
        title: String,
        reason_code: &'static str,
        message: String,
    },
    /// 该组有来源与落后副本，可以逐目标复核。
    Ready {
        title: String,
        source_member_id: String,
        targets: Vec<String>,
        /// 组内**没有进 `targets`、但原因是「判不了」**的成员（`versionStatus == unknown` 等）。
        ///
        /// 判据不变（它们绝不会被同步），但也不能静默消失：调用方要把它们逐条写进
        /// `skipped`，否则「成功 N + 失败 M」中间会凭空少几个副本（issue #62）。
        unverifiable: Vec<String>,
    },
}

/// 跨组安全批量同步：逐组、逐目标地只同步可安全快进的副本，返回跨组汇总报告。
///
/// 失败语义（issue #62：一次点击必须把所有可同步的副本都处理掉，不能卡在第一个）：
/// - 组级问题（详情读不出 / 没有安全来源 / 没有落后副本 / **有副本但无法判定先后**）进
///   `skippedGroups`，继续下一组；
/// - 目标级问题（复核失败 / 复核后不再快进 / **该目标写盘失败** / 该目标报
///   `needsRecovery`）进 `skipped` 或 `errors`，**继续下一个目标**；
/// - **批次级**问题（存储不可用、客户端操作锁抢不到、宿主运行态档位能力不成立）立刻停止：
///   余下目标进 `notAttempted`——它们是「没执行」，不是「失败」，回执上必须分得清。
///
/// 判据没有放宽：每个目标执行前都重新 `resolve_pair` + `preview_resolved_pair`，写入仍走
/// 内核的写前复核 / 条件更新 / 备份恢复，不存在「因为继续而半写」的目标。
pub fn sync_all_safe(
    client: SessionClient,
    scope: Option<WbVariant>,
    group_ids: &[String],
    restart: bool,
) -> Result<Value, String> {
    client.validate_scope(scope)?;
    let mut seen = HashSet::new();
    let group_ids = group_ids
        .iter()
        .map(String::as_str)
        .filter(|group_id| seen.insert(*group_id))
        .collect::<Vec<_>>();
    if group_ids.is_empty() {
        return Err("没有需要同步的会话组".to_string());
    }

    let mut report = json!({
        "client": client.as_str(),
        "variantScope": scope.map(WbVariant::as_str),
        "groups": [],
        "skippedGroups": [],
        "synced": [],
        "skipped": [],
        "errors": [],
        // 因批次级问题没被执行的目标：与 `errors` 分开，避免用户把「没跑」看成「跑了但失败」。
        "notAttempted": [],
        "needsRecovery": false,
        "temporaryFiles": [],
    });

    // 准备阶段：把所有组的复核都在关闭编辑器之前做完。为注定失败的请求打断用户是
    // 无谓的，而且编辑器只该关一次（见下方 `prepare_editor_window` 的调用）。
    let mut prepared: Vec<PreparedTarget> = Vec::new();
    for group_id in group_ids {
        let (title, source_member_id, targets) = match plan_group(client, scope, group_id) {
            GroupPlan::Skip {
                title,
                reason_code,
                message,
            } => {
                push_entry(
                    &mut report,
                    "skippedGroups",
                    json!({
                        "groupId": group_id,
                        "title": title,
                        "reasonCode": reason_code,
                        "message": message,
                    }),
                );
                continue;
            }
            GroupPlan::Ready {
                title,
                source_member_id,
                targets,
                unverifiable,
            } => {
                // 「判不了先后」的副本逐条记进 `skipped`：它们一个字节都没被写过（判据不变，
                // 仍然不进 `targets`），所以不能进 `errors`；但也不能凭空消失在
                // 「成功 N + 失败 M」的差额里。
                push_unverifiable_skips(&mut report, group_id, &unverifiable);
                (title, source_member_id, targets)
            }
        };
        // 本组真正入队的目标数：全部复核通过才计为「覆盖一个组」，避免前端 toast 把
        // 「一个副本都没同步的组」也算进「覆盖 M 个组」。
        let mut prepared_count = 0;
        for target_member_id in targets {
            match prepare_target(
                client,
                scope,
                group_id,
                &source_member_id,
                &target_member_id,
            ) {
                Ok((pair, selection)) => {
                    prepared.push(PreparedTarget {
                        group_id: group_id.to_string(),
                        title: title.clone(),
                        pair,
                        selection,
                    });
                    prepared_count += 1;
                }
                Err((reason_code, message)) => push_entry(
                    &mut report,
                    "skipped",
                    json!({
                        "groupId": group_id,
                        "targetMemberId": target_member_id,
                        "reasonCode": reason_code,
                        "message": message,
                    }),
                ),
            }
        }
        // 复核之后才写 `groups`：`prepared_count == 0` 的组不出现（只留 `skipped` 里的逐目标原因）。
        if prepared_count > 0 {
            push_entry(
                &mut report,
                "groups",
                json!({
                    "groupId": group_id,
                    "title": title,
                    "targetCount": prepared_count,
                }),
            );
        }
    }

    // 没有任何就绪目标：直接回报告，不关编辑器、也不制造「正在同步」的假象。
    if prepared.is_empty() {
        return Ok(report);
    }

    let target_uids = prepared
        .iter()
        .map(|target| target.pair.target.uid.as_str())
        .collect::<Vec<_>>();
    let guard = prepare_editor_window(client, restart, false, &target_uids)?;
    let editor_prepared = guard.is_some();
    // 执行段交给 `run_prepared`：它的错误与报告统一经 `settle_editor_window` 收尾，
    // 保证「关了的宿主一定重开」，也不会出现「写入失败但编辑器还关着」的状态。
    settle_editor_window(
        guard,
        run_prepared(client, scope, report, prepared, editor_prepared),
    )
}

/// 执行段的一个就绪目标：准备阶段已复核通过的一次「来源 → 该目标」安全快进。
pub(super) struct PreparedTarget {
    pub(super) group_id: String,
    /// 组标题：回执里每条失败的前缀，用户靠它定位到组。
    pub(super) title: String,
    pub(super) pair: PairContext,
    pub(super) selection: SyncSelection,
}

/// 执行段单个目标的结局（由 [`run_prepared_with`] 注入的执行器返回，因此编排语义可单测）。
pub(super) enum TargetOutcome {
    /// 子报告已产出：成功、目标内跳过、目标内错误都在这份报告里。
    Reported(Value),
    /// 目标级失败：只影响这一个目标，后面的继续跑。
    Failed(String),
    /// 批次级失败：共享资源不成立，后面的目标不再执行（记「未尝试」）。
    Aborted(String),
}

/// 执行段：顺序跑完所有就绪目标，把每份子报告的条目补上组号后并入跨组汇总。
fn run_prepared(
    client: SessionClient,
    scope: Option<WbVariant>,
    report: Value,
    prepared: Vec<PreparedTarget>,
    editor_prepared: bool,
) -> Result<Value, String> {
    Ok(run_prepared_with(report, prepared, |pair, selection| {
        // `from_ref`：每个目标只带自己那一条选择项，不为测试/拷贝多分配一次。
        let selections = std::slice::from_ref(selection);
        match run_pair_sync_scoped(client, scope, pair, selections, editor_prepared) {
            Ok(item) => TargetOutcome::Reported(item),
            Err(failure) => match failure.scope {
                SyncFailureScope::Target => TargetOutcome::Failed(failure.message),
                SyncFailureScope::Batch => TargetOutcome::Aborted(failure.message),
            },
        }
    }))
}

/// 执行段的编排（纯函数：不读存储、不碰编辑器，执行动作由 `execute` 注入）。
///
/// - `Reported`：子报告补 `groupId` 后并入；带 `needsRecovery` 时**额外**记一条能定位到
///   目标的失败，但**继续**后面的目标——恢复记录按档位/会话记，换一个账号仍然可以安全写入，
///   而每个目标写前都有复核、写时有条件更新与备份，不存在半写叠加；
/// - `Failed`：记进 `errors` 后继续（一次点击不能因为一个副本没写成而丢掉其余副本）；
/// - `Aborted`：记进 `errors` 后，**剩余目标一律记进 `notAttempted`**。
///
/// 「未尝试」与「失败」必须分开计数：前者没被碰过（一个字节都没写），后者动过且没做成。
/// 混在一起会让用户以为「又有 N 个失败了」。
pub(super) fn run_prepared_with<F>(
    mut report: Value,
    prepared: Vec<PreparedTarget>,
    mut execute: F,
) -> Value
where
    F: FnMut(&PairContext, &SyncSelection) -> TargetOutcome,
{
    // 批次级失败的原因：一旦成立，之后的目标不再执行。
    let mut aborted: Option<String> = None;
    for target in prepared {
        let PreparedTarget {
            group_id,
            title,
            pair,
            selection,
        } = target;
        let target_member_id = pair.target.member_id.clone();
        if let Some(reason) = aborted.as_deref() {
            push_entry(
                &mut report,
                "notAttempted",
                json!({
                    "groupId": group_id,
                    "title": title,
                    "targetMemberId": target_member_id,
                    "reasonCode": "batchAborted",
                    "message": format!(
                        "同批次的前序目标遇到批次级问题（{reason}），该目标本次未执行"
                    ),
                }),
            );
            continue;
        }
        match execute(&pair, &selection) {
            TargetOutcome::Reported(item) => {
                let mut item = item;
                stamp_group_id(&mut item, &group_id);
                let needs_recovery =
                    item.get("needsRecovery").and_then(Value::as_bool) == Some(true);
                merge_sync_report(&mut report, item);
                if needs_recovery {
                    push_entry(
                        &mut report,
                        "errors",
                        json!({
                            "groupId": group_id,
                            "targetMemberId": target_member_id,
                            "reasonCode": "needsRecovery",
                            "error": format!("{title}：该目标写入中断，需先完成恢复再同步"),
                        }),
                    );
                }
            }
            TargetOutcome::Failed(error) => push_entry(
                &mut report,
                "errors",
                json!({
                    "groupId": group_id,
                    "targetMemberId": target_member_id,
                    "reasonCode": "targetFailed",
                    "error": format!("{title}：{error}"),
                }),
            ),
            TargetOutcome::Aborted(error) => {
                push_entry(
                    &mut report,
                    "errors",
                    json!({
                        "groupId": group_id,
                        "targetMemberId": target_member_id,
                        "reasonCode": "batchAborted",
                        "error": format!("{title}：{error}"),
                    }),
                );
                aborted = Some(error);
            }
        }
    }
    report
}

/// 读一次组详情并决定该组怎么参与本次批量（不写盘、不碰编辑器）。
fn plan_group(client: SessionClient, scope: Option<WbVariant>, group_id: &str) -> GroupPlan {
    match detail(client, scope, group_id) {
        Ok(detail) => plan_from_detail(&detail),
        // 详情失败（组已删除 / 存储不可用 / 索引读不全）用原错误：用户需要看到真实原因。
        Err(error) => GroupPlan::Skip {
            title: String::new(),
            reason_code: "detailFailed",
            message: error,
        },
    }
}

/// 纯函数：把一份组详情折成「该组怎么参与本次批量」。
///
/// 判据全部来自既有载荷（`safeSourceMemberId` + 成员 `versionStatus`），不重算任何内容比较：
/// 有安全来源且存在 `behind` 成员才进批量，否则整组跳过并给出可读原因。
///
/// 跳过的两种口径（纯报告层面，**判据不变**：`unknown` 永远不会进 `targets`）：
/// - 有「没法判定」的副本 → `unverifiable`（请用户人工确认）；
/// - 一个都没有 → `noBehind`（确实没有待同步的副本）。
pub(super) fn plan_from_detail(detail: &Value) -> GroupPlan {
    let title = detail
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let Some(source_member_id) = detail
        .get("safeSourceMemberId")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return GroupPlan::Skip {
            title,
            reason_code: "noSafeSource",
            message: "该组无法确认安全同步来源（存在分歧），请打开该组手动选择保留哪一份"
                .to_string(),
        };
    };
    let targets = detail
        .get("members")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|member| {
            member.get("memberId").and_then(Value::as_str) != Some(source_member_id.as_str())
                && member.get("versionStatus").and_then(Value::as_str) == Some("behind")
        })
        .filter_map(|member| {
            member
                .get("memberId")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect::<Vec<_>>();
    if targets.is_empty() {
        // 「真的没有待同步」与「有副本但无法判定先后」必须分开：后者旧文案说成
        // 「可能已经是最新」，用户看到的就是「它说没事，但那些副本明明落后」。
        // 这里只换原因码与文案，不放宽任何判据（这些成员照旧不进 `targets`）。
        if has_unverifiable_member(detail, &source_member_id) {
            return GroupPlan::Skip {
                title,
                reason_code: "unverifiable",
                message: format!("该组有副本{UNVERIFIABLE_MESSAGE}"),
            };
        }
        return GroupPlan::Skip {
            title,
            reason_code: "noBehind",
            message: "该组没有待同步的副本（可能已经是最新）".to_string(),
        };
    }
    // 有落后副本可同步，但组内可能还夹着「判不了」的副本：它们不进 `targets`，
    // 由调用方逐条写进 `skipped` —— 否则它们会从回执里静默消失。
    let unverifiable = unverifiable_member_ids(detail, &source_member_id);
    GroupPlan::Ready {
        title,
        source_member_id,
        targets,
        unverifiable,
    }
}

/// 把「判不了先后」的副本逐条写进 `skipped`（与「复核后不再快进」走同一条展示路径）。
///
/// 语义上与 `errors` 严格区分：这些副本**没有被尝试写入**（判据不变），因此既不算成功、
/// 也不算失败；`reasonCode` 与整组跳过时同名同义（`unverifiable`）。
pub(super) fn push_unverifiable_skips(report: &mut Value, group_id: &str, member_ids: &[String]) {
    for member_id in member_ids {
        push_entry(
            report,
            "skipped",
            json!({
                "groupId": group_id,
                "targetMemberId": member_id,
                "reasonCode": "unverifiable",
                "message": UNVERIFIABLE_MESSAGE,
            }),
        );
    }
}

/// 成员状态是否**已知**（结论已经定了，不需要用户再确认）。
///
/// - 有内容可快进：`behind`（它会不会被同步由 `targets` 决定，但状态本身是明确的）；
/// - 没有可快进内容：`latest` 已最新、`stale` 已失效、`superseded` 已被替代、`missing`
///   内容不存在 —— 原因都写在载荷里。
///
/// 其余（`unknown`、缺字段、非字符串、未知取值）都表示「判不了先后」，需要人工确认。
fn has_known_status(member: &Value) -> bool {
    matches!(
        member.get("versionStatus").and_then(Value::as_str),
        Some("latest" | "behind" | "stale" | "superseded" | "missing")
    )
}

/// 组内「判不了先后」的副本成员 id（不含来源自己）。
///
/// 来源自己不算：它的状态本来就由 `safeSourceMemberId` 决定，不是「待同步的副本」。
/// 缺 `memberId` 的残形载荷产不出条目（但仍会让整组落到 `unverifiable`，见
/// [`has_unverifiable_member`]）——没有 id 就无法定位到具体副本。
fn unverifiable_member_ids(detail: &Value, source_member_id: &str) -> Vec<String> {
    detail
        .get("members")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|member| member.get("memberId").and_then(Value::as_str) != Some(source_member_id))
        .filter(|member| !has_known_status(member))
        .filter_map(|member| {
            member
                .get("memberId")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect()
}

/// 该组里是否存在「无法判定先后」的副本（不含来源自己，含缺 `memberId` 的残形载荷）。
///
/// 判定口径就是 `graph` 给出的成员状态，见 [`has_known_status`]：`latest` / `behind` /
/// `stale` / `superseded` / `missing` 都是**已知**结论；`unknown`（缺可验证的配对基线、内容
/// 不可读）以及状态缺失 / 非字符串 / 未知取值都表示「判不了」，需要用户人工确认。
fn has_unverifiable_member(detail: &Value, source_member_id: &str) -> bool {
    detail
        .get("members")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|member| member.get("memberId").and_then(Value::as_str) != Some(source_member_id))
        .any(|member| !has_known_status(member))
}

/// 单个目标的复核：先 `resolve_pair`，再 `preview_resolved_pair` 确认仍是安全快进。
///
/// 只有 `verdict == "fastForward"` 才用 `parse_selection(.., "fastForward")` 入队：
/// 复核结果变了（别人刚写了这个副本）就只跳过，不给这条目标任何其它写入模式。
fn prepare_target(
    client: SessionClient,
    scope: Option<WbVariant>,
    group_id: &str,
    source_member_id: &str,
    target_member_id: &str,
) -> Result<(PairContext, SyncSelection), (&'static str, String)> {
    let pair = resolve_pair(client, scope, group_id, source_member_id, target_member_id)
        .map_err(|error| ("previewFailed", error))?;
    let preview =
        preview_resolved_pair(client, scope, &pair).map_err(|error| ("previewFailed", error))?;
    if preview.get("verdict").and_then(Value::as_str) != Some("fastForward") {
        // 与 `sync_safe_batch` 同一句文案（单一来源口径：用户两次看到的解释必须一致）。
        return Err((
            "recheckNotFastForward",
            "重新检查后该副本不再属于安全快进范围".to_string(),
        ));
    }
    let token = preview
        .get("previewToken")
        .and_then(Value::as_str)
        .ok_or(("previewFailed", "重新预览未返回可执行凭据".to_string()))?;
    let selection = parse_selection(group_id, token, "fastForward")
        .map_err(|error| ("previewFailed", error))?;
    Ok((pair, selection))
}

/// 给子报告的每条 `synced` / `skipped` / `errors` 补上 `groupId`。
///
/// 跨组汇总后必须还能回溯到具体会话组：内核已经带 `groupId` 的条目不覆盖，只补缺失的。
pub(super) fn stamp_group_id(item: &mut Value, group_id: &str) {
    for key in ["synced", "skipped", "errors"] {
        let Some(items) = item.get_mut(key).and_then(Value::as_array_mut) else {
            continue;
        };
        for entry in items {
            if let Value::Object(map) = entry {
                map.entry("groupId").or_insert_with(|| json!(group_id));
            }
        }
    }
}

/// 往报告的数组槽位追加一条记录（槽位缺失或不是数组时补成数组，与 `merge_sync_report` 同风格）。
fn push_entry(report: &mut Value, key: &str, entry: Value) {
    let Value::Object(map) = report else {
        return;
    };
    match map.entry(key.to_owned()).or_insert_with(|| json!([])) {
        Value::Array(items) => items.push(entry),
        slot => *slot = json!([entry]),
    }
}
