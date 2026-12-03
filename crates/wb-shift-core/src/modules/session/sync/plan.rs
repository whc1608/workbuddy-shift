//! 同步写入计划：逐项重新校验凭据与内容版本，输出可执行计划或跳过 / 拒绝原因。
use super::*;
use crate::modules::rewrite::rewrite_ids_in_text;
// 侧别与原因的措辞只有一份实现（`session_link::sync_decision`），VS Code 入口共用。
use crate::modules::session_link::unverifiable_sides;

/// 校验通过后的执行计划：写入阶段与报告所需的全部已核对信息。
///
/// 正文快照来自同一次读取（在档位锁内、App 已停止写入之后），执行时不再回读来源，
/// 避免执行与校验之间的 TOCTOU。
pub(in crate::modules::session) struct SyncWritePlan {
    pub(in crate::modules::session) group_id: String,
    pub(in crate::modules::session) mode: SyncMode,
    pub(in crate::modules::session) verdict: SyncVerdict,
    pub(in crate::modules::session) source_member: LinkMember,
    pub(in crate::modules::session) target_member: LinkMember,
    pub(in crate::modules::session) source_snapshot: ContentSnapshot,
    pub(in crate::modules::session) target_snapshot: ContentSnapshot,
    /// 待写入目标的新正文：来源正文按本副本 sessionId 替换为目标 sessionId。
    pub(in crate::modules::session) incoming_text: String,
    /// 待写入正文的归一化内容（执行后据此复算摘要核验）。
    pub(in crate::modules::session) incoming: NormalizedContent,
    /// 提交前该成员对的基线引用（清单里记录，便于人工比对）。
    pub(in crate::modules::session) old_baseline_ref: Option<String>,
    /// 本次是否把目标对齐为 `archived`：状态模式下是唯一动作，正文模式下是副作用。
    pub(in crate::modules::session) archive_target: bool,
    /// 目标行在写入前的 `status`：事务内条件 UPDATE 的前置值；缺列时为 None。
    pub(in crate::modules::session) target_status_before: Option<String>,
    pub(in crate::modules::session) reason: String,
}

impl SyncWritePlan {
    pub(in crate::modules::session) fn source_records(&self) -> usize {
        self.source_snapshot.normalized.record_count
    }
}

/// 单条同步选择的校验结果。
pub(in crate::modules::session) enum SyncItemOutcome {
    /// 全部前置条件通过，可进入写入阶段（计划体较大，装箱避免枚举体积失衡）。
    Validated {
        mode: SyncMode,
        verdict: SyncVerdict,
        plan: Box<SyncWritePlan>,
    },
    /// 版本变化/前置条件不满足：跳过该项，不沿用用户旧选择。
    Skipped {
        reason: &'static str,
        message: String,
        verdict: Option<SyncVerdict>,
    },
    /// 入参或凭据非法、模式越权：拒绝，不静默执行。
    Rejected { message: String },
}

/// 重新校验单条选择：凭据、身份、成员、基线、正文逐项核对（design §5.2）。
pub(in crate::modules::session) fn plan_sync_selection(
    context: &SyncContext,
    store: Option<&LinkStore>,
    selection: &SyncSelection,
) -> SyncItemOutcome {
    plan_sync_selection_with_hook(context, store, selection, || {})
}

/// 计划校验主体；`between_reads` 只在「仅来源变动、准备重算一次」时被调用一次。
///
/// 生产路径传入空闭包（[`plan_sync_selection`]）；单测借它**在两次读取之间**改动文件，
/// 才能复现「重算后仍然失配」这种原本只能靠真实竞态撞上的时序（R10-01c）。
pub(in crate::modules::session) fn plan_sync_selection_with_hook(
    context: &SyncContext,
    store: Option<&LinkStore>,
    selection: &SyncSelection,
    between_reads: impl FnOnce(),
) -> SyncItemOutcome {
    let paths = context.paths;
    let source_paths = context.source_paths;
    let (source_uid, target_uid) = (context.source_uid, context.target_uid);
    // 凭据必须是我们服务端保存过的：伪造的 id 读不到，直接拒绝。
    let Some(token) = session_link::load_preview_token(paths, &selection.preview_token) else {
        return SyncItemOutcome::Rejected {
            message: "检查结果不存在或已失效，请重新检查后再操作".to_string(),
        };
    };
    let binding = &token.binding;
    // 组级 variant 是创建档位，不作为过滤（跨档组两方向都可同步）；
    // 身份由凭据的组成员绑定与指纹校验（verify_preview）逐项兜底。
    if binding.group_id != selection.group_id {
        return SyncItemOutcome::Rejected {
            message: "检查结果与所选会话不匹配，已拒绝".to_string(),
        };
    }
    let skip = |message: String| SyncItemOutcome::Skipped {
        reason: REASON_PREVIEW_STALE,
        message,
        verdict: Some(binding.verdict),
    };
    // 来源身份取登录态、目标身份取入参：与预览不一致说明账号已经变了。
    if binding.source.uid != source_uid || binding.target.uid != target_uid {
        return skip("账号已变化，检查结果已失效".to_string());
    }
    let Some(store) = store else {
        return skip("同步记录不存在或不可用，检查结果已失效".to_string());
    };
    // 组查找只按 id：跨档组的组级 variant 是创建档位，不作为身份过滤；
    // 两侧成员身份由 active_member_for 与凭据中的成员绑定逐项校验。
    let Some(group) = store
        .groups
        .iter()
        .find(|group| group.id == selection.group_id)
    else {
        return skip("会话的关联关系已不存在，检查结果已失效".to_string());
    };
    let (Some(source_member), Some(target_member)) = (
        session_link::active_member_for(group, source_uid),
        session_link::active_member_for(group, target_uid),
    ) else {
        return skip("对应的会话已失效，检查结果已失效".to_string());
    };
    // 会话行缺失/归属异常：成员实际已失效（与预览的判定口径一致），提前拦下不写。
    // 源行在源档读、目标行在目标档读（跨档时不同数据库）。
    if !member_row_owned_by(source_paths, source_member)
        || !member_row_owned_by(paths, target_member)
    {
        return skip("会话记录缺失或归属异常，检查结果已失效".to_string());
    }
    // 重新加载正文、基线与判定，再与凭据逐项核对；任一变化都跳过（含显式覆盖）。
    // 比较口径必须与预览一致（同组 id 集合遮蔽，issue #46 / #49）：只用单侧口径时，
    // 副本 `_meta` 里的源 id 会让复核重新判成 diverge，于是「预览可同步 → 执行被跳过」。
    let mut state = observe_live(source_paths, paths, group, source_member, target_member);
    let mismatches = session_link::verify_preview(&token, &state.live);
    // 本次是否因为「只有来源变了」重算过一次；`Some(n)` 里的 n 是来源新增的记录数，
    // 既用于跳过文案，也用于成功报告的标注。**只赋一次**：这里没有循环、没有递归。
    let mut recomputed: Option<usize> = None;
    if !mismatches.is_empty() {
        // issue #49 的第二条路径：来源就是用户正在聊的那个会话，预览到确认之间又追加了
        // 内容，凭据因此失配。只要目标、基线、组结构与归档状态都没变，来源侧的长大就
        // 不该让用户白点一次「以此为准」——但**只放宽来源这一侧**：目标侧变化是真冲突，
        // 基线失效则无从验证，两者必须继续拦（见 `source_only_content_drift`）。
        //
        // `StatusOnly` 不参与重算：它正文零写入，来源追加与它无关，而按新判定重走归档
        // 门禁会把原本「跳过 + 请重新检查」变成「拒绝」，反而是行为回退。
        if selection.mode == SyncMode::StatusOnly
            || !source_only_content_drift(&token.binding, &state)
        {
            return skip(stale_preview_message(&token.binding, &mismatches, &state));
        }
        // 唯一的一次重算：重读两侧与基线，用新快照重新判定。
        between_reads();
        let fresh = observe_live(source_paths, paths, group, source_member, target_member);
        if !source_only_content_drift(&token.binding, &fresh) {
            // 重算后仍失配（目标也变了 / 内容变得不可验证 / 基线或组变了）：回到原跳过路径，
            // 不重试、不追赶活跃会话。
            let fresh_mismatches = session_link::verify_preview(&token, &fresh.live);
            return skip(stale_preview_message(
                &token.binding,
                &fresh_mismatches,
                &fresh,
            ));
        }
        let appended = fresh
            .live
            .source
            .record_count
            .saturating_sub(token.binding.source.record_count);
        // 用户请求的 mode 是**按预览那一刻的判定**授权的：重算后仍必须允许，unknown 永远不行
        // （`allows` 对 unknown 恒为 false，覆盖不能绕过未知）。
        if !fresh.decision.verdict.allows(selection.mode) {
            return skip(format!(
                "{}，重算后该组判定为 {}，不再允许以 {} 模式同步，请重新检查",
                source_change_phrase(appended),
                fresh.decision.verdict.as_str(),
                selection.mode.as_str()
            ));
        }
        state = fresh;
        recomputed = Some(appended);
    }
    let source_content = &state.source_content;
    let target_content = &state.target_content;
    let decision = &state.decision;
    // 本次是否随写入把目标对齐为归档：凭据里授权过才允许，且必须在本次重新核验。
    let archive_authorized = binding.archive_action.as_deref() == Some(ARCHIVE_ACTION_STATUS_ONLY);
    // 判定已按当前内容重算：mode 必须仍然成立，unknown 不得被覆盖绕过。
    // `StatusOnly` 不属于任何正文判定（`allows` 恒为 false），走独立的归档资格门禁。
    if selection.mode == SyncMode::StatusOnly {
        if !archive_authorized {
            return SyncItemOutcome::Rejected {
                message: "该组本次不提供仅同步归档的操作，已拒绝".to_string(),
            };
        }
        if !matches!(
            decision.verdict,
            SyncVerdict::Identical | SyncVerdict::Ahead
        ) {
            return SyncItemOutcome::Rejected {
                message: format!("该组判定为 {}，不允许仅同步归档", decision.verdict.as_str()),
            };
        }
    } else if !decision.verdict.allows(selection.mode) {
        // 前缀逐字保留（前端提示与既有测试按 `该组判定为 X，不允许以 Y 模式同步` 匹配），
        // 只在后面补上判定自己的原因：`decide_sync` 已经算出了「两边各改了什么」「哪一侧
        // 内容无法确认、坏在第几行」这些可读事实，丢掉它们用户只剩一句没有信息量的话，
        // 只能反复回报同一个 issue（issue #3 三轮仍未定位）。
        return SyncItemOutcome::Rejected {
            message: format!(
                "该组判定为 {}，不允许以 {} 模式同步：{}",
                decision.verdict.as_str(),
                selection.mode.as_str(),
                decision.reason
            ),
        };
    }
    // 判定非 unknown 必然双方正文可验证（decide_sync 的前置条件），这里仍然显式兜底。
    // 兜底文案同样要带上「哪一侧、为什么」：正文末行半截、成员行缺失、预览过期是不同的
    // 故障，用户与排障者必须能从这句话里分辨出来。
    let (ContentState::Ready(source_snapshot), ContentState::Ready(target_snapshot)) =
        (source_content, target_content)
    else {
        // 两侧都不可验证时才走到这里；真出现「两侧都可验证」的误用，也不能编造原因。
        return skip(match unverifiable_sides(source_content, target_content) {
            Some(sides) => format!("双方内容不可验证，检查结果已失效（{sides}）"),
            None => "双方内容不可验证，检查结果已失效".to_string(),
        });
    };
    // 归档资格在写入前重新核验（来源仍已归档、目标仍在终态白名单）；任一项不满足
    // 整体判为预览失效，不静默执行另一组副作用。
    let target_status_before = if archive_authorized {
        let source_status = match read_member_status(source_paths, &source_member.session_id) {
            Ok(status) => status,
            Err(error) => return SyncItemOutcome::Rejected { message: error },
        };
        let target_status = match read_member_status(paths, &target_member.session_id) {
            Ok(status) => status,
            Err(error) => return SyncItemOutcome::Rejected { message: error },
        };
        if !archive_qualifies(&source_status, &target_status) {
            return skip("会话的归档状态已变化，检查结果已失效".to_string());
        }
        match target_status {
            SessionStatus::Present(status) => status,
            _ => return skip("会话的归档状态已变化，检查结果已失效".to_string()),
        }
    } else {
        None
    };
    // 正文模式：目标正文 = 来源正文，只把本副本 sessionId 换成目标 sessionId。
    // 状态模式：正文零写入，待写入内容就是目标自己的快照（恢复据此核验「正文没被改」）。
    let (incoming_text, incoming) = if selection.mode == SyncMode::StatusOnly {
        (
            target_snapshot.text.clone(),
            target_snapshot.normalized.clone(),
        )
    } else {
        // 逐行精确等值替换，不是整串 `.replace()`：用户消息里「包含但不等于」来源 id 的
        // 文字（「见会话 `<id>`-backup」这类贴过的日志）属于用户内容，整串替换会把它静默
        // 改写成目标 id；而 `session_link` 的摘要把 id 归一成占位符，写后自检抓不到这类
        // 破坏。与 IDE 通道、本通道的复制路径共用 `modules::rewrite` 同一份实现。
        let mut incoming_text = rewrite_ids_in_text(
            &source_snapshot.text,
            &source_member.session_id,
            &target_member.session_id,
        );
        // 来源会话已经结束，却把最后一条 assistant 消息留在 `incomplete`——这正是
        // 「副本永久思考中」的那个残缺，同步（覆盖与追加都走这条路）不能原样搬过去。
        // 来源仍在运行时按原字节搬运（见 [`source_settled_for_normalize`]）。
        //
        // 归一放在**这里**而不是写入阶段：下面紧接着按同一份 `incoming_text` 重算
        // `incoming`，于是备份清单的原始/归一化摘要、`expected_content_digest`、
        // 写后校验与配对基线全部自动落在归一后的内容上，不需要第二套基准。
        if source_settled_for_normalize(source_paths, &source_member.session_id) {
            incoming_text = normalize_body_tail(&incoming_text, NORMALIZE_REASON_SYNC);
        }
        let incoming =
            match session_link::normalize_jsonl(&incoming_text, &target_member.session_id) {
                Ok(normalized) => normalized,
                Err(reason) => {
                    return SyncItemOutcome::Rejected {
                        message: format!("目标内容无法按来源内容生成（{reason}），已拒绝"),
                    }
                }
            };
        (incoming_text, incoming)
    };
    // 报告里的标注（纯增量）：重算过的项在既有 `reason` 前加一句前缀，前端读不到
    // `message` 也不影响任何既有字段的语义与取值。
    let reason = match recomputed {
        Some(appended) => format!(
            "已按最新内容重算（来源新增 {appended} 条）：{}",
            state.decision.reason
        ),
        None => state.decision.reason.clone(),
    };
    SyncItemOutcome::Validated {
        mode: selection.mode,
        verdict: decision.verdict,
        plan: Box::new(SyncWritePlan {
            group_id: selection.group_id.clone(),
            mode: selection.mode,
            verdict: decision.verdict,
            source_member: source_member.clone(),
            target_member: target_member.clone(),
            source_snapshot: source_snapshot.clone(),
            target_snapshot: target_snapshot.clone(),
            incoming_text,
            incoming,
            old_baseline_ref: state.live.baseline_ref.clone(),
            archive_target: archive_authorized,
            target_status_before,
            reason,
        }),
    }
}

/// 一次「两侧与基线重新读取」的观测结果。
///
/// 判定、凭据绑定与写入计划都从**同一份快照**推出：三次读取（来源、目标、基线）之间
/// 若来源又长了，重算就再取一份完整快照，绝不把两次读取的结果拼在一起用。
struct LiveSyncState {
    source_content: ContentState,
    target_content: ContentState,
    decision: SyncDecision,
    live: PreviewBinding,
}

/// 重新读取两侧正文、基线与判定（跨档时两侧各读自己的档位）。
///
/// 比较口径必须与预览一致（组内 id 全遮蔽）：只用单侧口径时，副本 `_meta` 里的源 id
/// 会让复核重新判成 diverge，于是「预览可同步 → 执行被跳过」（issue #46 / #49）。
fn observe_live(
    source_paths: &SessionPaths,
    paths: &SessionPaths,
    group: &LinkGroup,
    source_member: &LinkMember,
    target_member: &LinkMember,
) -> LiveSyncState {
    let mask = session_link::GroupMask::of(group);
    let source_content =
        member_content_state_masking(source_paths, &source_member.session_id, mask.ids());
    let target_content = member_content_state_masking(paths, &target_member.session_id, mask.ids());
    let baseline = session_link::load_pair_baseline(
        paths,
        group,
        &source_member.member_id,
        &target_member.member_id,
    );
    let decision = session_link::decide_sync(&source_content, &target_content, &baseline);
    let live = live_preview_binding(PreviewInput {
        group,
        source: Side {
            member: source_member,
            content: &source_content,
        },
        target: Side {
            member: target_member,
            content: &target_content,
        },
        baseline: &baseline,
        verdict: decision.verdict,
        archive: &preview_archive_state(
            source_paths,
            &source_member.session_id,
            paths,
            &target_member.session_id,
        ),
    });
    LiveSyncState {
        source_content,
        target_content,
        decision,
        live,
    }
}

/// 凭据与实时绑定除「来源侧内容摘要」外是否逐项相同。
///
/// 特意**排除** `verdict`：来源追加内容后判定会被重算（fastForward 仍可能是 fastForward，
/// 也可能变成别的），凭据里的旧判定值本身不作为放行依据——放行依据永远是重算后的判定
/// 是否仍然允许用户请求的 mode。
fn binding_matches_except_source_content(expected: &PreviewBinding, live: &PreviewBinding) -> bool {
    expected.variant == live.variant
        && expected.group_id == live.group_id
        && expected.group_fingerprint == live.group_fingerprint
        // 来源的身份字段（成员 id / 账号 / 会话 id）一个都不许变：变的是「换个副本」，
        // 不是「同一个会话又长了」，不能靠重算放行。
        && expected.source.member_id == live.source.member_id
        && expected.source.uid == live.source.uid
        && expected.source.account_id == live.source.account_id
        && expected.source.session_id == live.source.session_id
        // 目标侧整份绑定逐字段比对（含原始/归一化摘要与记录数）：目标变了就必须拦。
        && expected.target == live.target
        && expected.baseline_ref == live.baseline_ref
        && expected.baseline_total_digest == live.baseline_total_digest
        && expected.baseline_record_count == live.baseline_record_count
        && expected.source_status == live.source_status
        && expected.target_status == live.target_status
        && expected.archive_action == live.archive_action
}

/// 来源侧内容摘要是否变了（三个量任一不同，与 `member_binding` 的装配口径一致）。
fn source_content_drifted(expected: &PreviewMemberBinding, live: &PreviewMemberBinding) -> bool {
    expected.raw_digest != live.raw_digest
        || expected.normalized_digest != live.normalized_digest
        || expected.record_count != live.record_count
}

/// 失配是否**只**来自「来源侧内容变化」（唯一允许重算一次的形态）。
///
/// 三条同时成立才算：①两侧正文都可验证（否则没有可执行的计划）；②除来源内容摘要外，
/// 组结构、目标绑定、基线、冻结的归档状态全部与凭据一致；③来源内容确实变了。
/// 目标侧变化、基线失效、成员替换都不在此列——那是真冲突与不可验证，必须继续拦。
fn source_only_content_drift(expected: &PreviewBinding, state: &LiveSyncState) -> bool {
    matches!(state.source_content, ContentState::Ready(_))
        && matches!(state.target_content, ContentState::Ready(_))
        && binding_matches_except_source_content(expected, &state.live)
        && source_content_drifted(&expected.source, &state.live.source)
}

/// 来源侧变化该怎么向用户说：追加了 N 条时给条数，否则只说「有变化」。
///
/// 不写死「追加」：来源也可能被改写（条数不变、摘要变了），把改写说成「追加 0 条」
/// 会让用户以为工具算错了。
fn source_change_phrase(appended: usize) -> String {
    if appended > 0 {
        format!("来源刚追加了 {appended} 条")
    } else {
        "来源内容刚有变化".to_string()
    }
}

/// 预览失配时的跳过文案（前缀逐字保留，只在后面补充信息）。
///
/// 这里是 issue #3 的真实路径：预览时正文完好、之后正文损坏，凭据核对会先命中（它排在
/// 模式门禁之前），于是用户只看得到「内容已变化」，看不到「坏在第几行」。至少一侧不可
/// 验证时把当前内容状态补在后面；两侧都 Ready 只是内容变多变少时不补「哪一侧坏了」，
/// 那种情况没有「哪一侧坏了」可讲，改为补上「来源刚追加了 N 条」（issue #49）。
fn stale_preview_message(
    expected: &PreviewBinding,
    mismatches: &[String],
    state: &LiveSyncState,
) -> String {
    let head = format!("检查结果已失效：{}", mismatches.join("；"));
    if let Some(sides) = unverifiable_sides(&state.source_content, &state.target_content) {
        return format!("{head}（当前内容状态：{sides}）");
    }
    let appended = state
        .live
        .source
        .record_count
        .saturating_sub(expected.source.record_count);
    if appended > 0 && source_content_drifted(&expected.source, &state.live.source) {
        return format!("{head}（{}，请重新检查）", source_change_phrase(appended));
    }
    head
}

/// 同步上下文中不变的输入（避免逐项重复解析身份）。
///
/// 源 / 目标解耦：`paths` 恒为目标档（写侧），`source_paths` 恒为源档（读侧）；
/// 同档同步时两者相同，跨档同步时指向不同数据根。
pub(in crate::modules::session) struct SyncContext<'a> {
    pub(in crate::modules::session) paths: &'a SessionPaths,
    pub(in crate::modules::session) variant: WbVariant,
    pub(in crate::modules::session) source_paths: &'a SessionPaths,
    pub(in crate::modules::session) source_variant: WbVariant,
    pub(in crate::modules::session) source_uid: &'a str,
    pub(in crate::modules::session) source_account_id: Option<String>,
    pub(in crate::modules::session) target_uid: &'a str,
    pub(in crate::modules::session) target_account_id: Option<String>,
    /// 本次进入写入前仍未完成的操作（同一目标上不得再写一次）。
    pub(in crate::modules::session) pending: &'a [Operation],
}
