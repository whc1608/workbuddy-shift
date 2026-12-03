# R13 · QA 复核报告（p5-qa）

分支 `r13/p5-qa`，基线 `dd2a164`，工作树 `D:\wb-shift-r13\p5-qa`。
本轮只改测试与文档：`crates/wb-shift-core/src/modules/refresh.rs`（+2 个用例）、
`docs/ARCHITECTURE.md`（豁免表行数 5592 → 5686）。**未改任何生产代码**。

---

## A · 37 条差额：确定答案（不是推测）

数字闭合（两条独立路径得到同一个 37）：

| 量 | 值 |
| --- | --- |
| `crates/wb-shift-core/` 里 `#[test]`/`#[tokio::test]` 属性数 | **2017**（其中 `tests/*.rs` 集成测试 7 条，`src/` 2010 条） |
| `cargo test -p wb-shift-core --lib -- --list` | **1973** |
| `cargo test -p wb-shift-core --all-targets -- --list` | **1980** |
| 差额 | 2010 − 1973 = **37**；2017 − 1980 = **37** |

37 条归类（互斥、穷尽，逐条用例名见 `evidence/A-diff37-classification.md`）：

| 类 | 条数 | 举例 |
| --- | --- | --- |
| `#[cfg(unix)]` | 12 | `session/tests/copy.rs:667 body_write_failure_reports_error_without_db_row` |
| `#[cfg(target_os = "macos")]` | 14 | `process/macos.rs:501 macos_parse_ps_row_extracts_pid_and_args` |
| `#[cfg(not(any(macos, windows)))]`（=Linux） | 3 | `codebuddy_cn_ide/tests/switch.rs:151 linux_exec_program_drops_field_codes_and_env_prefix` |
| `#[cfg(target_os = "linux")]` | 2 | `vscode_cn_inject/tests/inject.rs:252 linux_inject_then_read_roundtrip` |
| `#[cfg(not(target_os = "windows"))]` | 1 | `vscode_cn_inject/tests/inject.rs:82 cbc_roundtrip_with_known_password` |
| 父模块声明处 cfg（属性本身无 cfg） | 1 | `linux_keyring.rs:115 missing_application_returns_none`（`modules/mod.rs:26` 的 `#[cfg(target_os = "linux")] pub mod linux_keyring;`） |
| **在从未被编译的文件里** | **4** | `vscode_session_sync/tests/exec.rs` 的 4 条 |
| 合计 | **37** | |

7 条集成测试**不属于**差额（`--all-targets` 收得到，只有 `--lib` 收不到）：
`comm -13 core-lib-collected.txt core-alltargets-collected.txt` 恰好 7 条，全部来自 `tests/*.rs`。

**没有被"误伤"的用例**：除了下面那条死文件，没有发现"本该在本平台跑却因 cfg 写错从未编译"的用例。

### 唯一一条真缺陷：`tests/exec.rs` 是死副本

见「新发现缺陷 #1」。

证据：`evidence/A-37-diff-answer.md`、`evidence/A-diff37-classification.md`、`evidence/diff37.mjs`、
`evidence/classify37.mjs`、`evidence/scan-dead-test-fragments.py`、`evidence/core-lib-collected.txt`、
`evidence/core-alltargets-collected.txt`、`evidence/diff37-core-lib.json`。

命令：
```bash
cargo test -p wb-shift-core --lib -- --list 2>$EV/lib-list.stderr.txt \
  | grep -E ': test$' | sed 's/: test$//' | sort > $EV/core-lib-collected.txt
cargo test -p wb-shift-core --all-targets -- --list 2>$EV/core-alltargets-list.stderr.txt \
  | grep -E ': test$' | sed 's/: test$//' | sort > $EV/core-alltargets-collected.txt
node $EV/diff37.mjs crates/wb-shift-core $EV/core-lib-collected.txt $EV/diff37-core-lib.json
node $EV/classify37.mjs $EV/diff37-core-lib.json $EV/A-diff37-classification.md
python $EV/scan-dead-test-fragments.py
```

---

## B · 前端 4 个测试文件 + 变异检验 + lint 基线

判定：`legacy-import-state` **强**、`result-notice` **强但 `sessionSync` 整块零覆盖**、
`settings-toc-render` **强**、`add-linked-session-dialog` **混合**（`copyPlanSummary` 强 / 归属说明只锁文案）。

变异检验（7 个，全部 `git checkout --` 复原；复原后 `git status --short` 只剩本轮有意改动）：

| # | 变异 | 结果 |
| --- | --- | --- |
| M1 | `classCount` 的 `exists` 返回 `summary.importable` | 红（2 条） |
| M2 | `groupsToImport` 把 `exists` 也算进"会写入" | 红（1 条） |
| **R1** | 同步块"跳过"也报成 error | **绿 → 空转** ⚠ |
| R2 | 归档块"跳过"也报成 error | 红（1 条） |
| R3 | `noop` 项也计入"已补齐归档" | 红（1 条） |
| T1 | 目录不再过滤空标题 | 红（1 条） |
| A1 | `copyPlanSummary` 无条件列出 0 类 | 红（1 条） |

lint 基线对照（`dedf083` detached worktree + `pnpm install` + `pnpm run lint`）：
两边都是 **9 warnings，全为 `react-hooks/exhaustive-deps`**；逐条 diff 只有一处行号位移
（`switch-account-dialog.tsx` 119 → 131，同文件同 rule）。**结论：9 条全部来自基线，没有被"换了一批"，棘轮没被放宽。**

详见 `evidence/B-frontend-tests.md`、`evidence/lint-{current,baseline}-{raw,warnings}.txt`、`evidence/lint-diff.txt`、
`evidence/mutation-{R3,T1,A1}.txt`。

---

## C · 6 个 `#[ignore]` 用例

| 用例 | 本机能跑 | 结果 |
| --- | --- | --- |
| `evidence_ownership_boundary_numbers` | **能**（自带合成沙箱） | ✅ **通过 0.28s**，6 组数字断言全绿 |
| `storage_bench_before_after` | **能**（合成 20,301 文件树） | ✅ **通过 49.77s**：一屏 2658ms → 967ms（64% 更快），走盘 21383 → 1543（93% 更少） |
| `r10_sample_meta_rewrite_diff_rate` | 不能（需 41MB 真实正文） | 未跑；缺 `WB_SAMPLE_PATH` 时**硬失败**，不假绿 |
| `r10_real_sample_acceptance` / `r10_list_perf_evidence` / `r10_cost_breakdown` | 不能（需同一份真实样本） | 未跑；缺样本时**静默 return（假绿）** → 见缺陷 #3 |

有样本后怎么跑（一条命令）：
```bash
R10_SAMPLE="<样本>/<sessionId>.jsonl" cargo test -p wb-shift-core --lib r10_ -- --ignored --nocapture --test-threads=1
WB_SAMPLE_PATH="<样本>/<sessionId>.jsonl" cargo test -p wb-shift-core --lib r10_sample_meta_rewrite_diff_rate -- --ignored --nocapture
```
**没有伪造样本**（伪造的行分布会让 97.5% / ≤1% 这两个差异率失去意义）。

建议（不擅自改）：`evidence_ownership_boundary_numbers` 的 `#[ignore]` 已过时——它不需要真实样本、断言全部可判定，
应该去掉 ignore 并默认用 `temp_dir()` 自建 home（现在缺 `R10_02B_EVIDENCE_HOME` 时会静默 return）。

详见 `evidence/C-ignored-tests.md`。

---

## D · 跨平台：只做可行性评估 → **本机做不了，需 CI**

- `rustup target add x86_64-unknown-linux-gnu` → **失败**：`rust-std-1.98.1-x86_64-unknown-linux-gnu` 在配置的 TUNA 镜像上 **404**。
- `cargo check -p wb-shift-core --target aarch64-apple-darwin`（target 已装）→ **失败**：
  `error occurred in cc-rs: failed to find tool "cc"`（缺面向 darwin 的 C 交叉工具链 / macOS SDK）。
- `docker info` → 守护进程没起（`npipe:////./pipe/docker_engine` 连不上）。

结论：Windows 之外的两个平台在本机连 `cargo check` 的前置条件都不具备，补齐需要联网装新工具链（本轮成本约束排除）。
真正覆盖只能来自 CI 三平台 runner。**"跨平台未验证"这条本轮没有消除，只是把原因钉死了**。
附带价值：A 节列出的 33 条 cfg 门控用例就是"CI 必须跑"的具体清单。
详见 `evidence/D-crossplatform.md`。

---

## E · `tauri build`：**能产出安装包**

| 步骤 | 结果 |
| --- | --- |
| 前置（`dist/` + `companion-runtime-x86_64-pc-windows-gnu.exe` + 图标） | ✅ 全部就绪（`pnpm run build:desktop` 产出 8.86 MB 的 runtime） |
| `pnpm run tauri build --debug --no-bundle` | ✅ **成功** 3m50s → `target/debug/workbuddy-shift-desktop.exe`（252.9 MB，debug） |
| `pnpm run tauri build --debug --bundles nsis` | ✅ **安装包产出了**：`target/debug/bundle/nsis/WorkBuddy Shift_0.7.4_x64-setup.exe`（30.59 MiB）；makensis 由 Tauri 自动下到 `%LOCALAPPDATA%\tauri\NSIS` |
| 之后失败的一步 | ❌ `A public key has been found, but no private key`（`createUpdaterArtifacts: true` 需要 `TAURI_SIGNING_PRIVATE_KEY`；按 AGENTS §8 不读本机密钥） |

一条真实 warning（不阻塞）：`ld.exe: .rsrc merge failure: multiple non-default manifests` —— windows-gnu 的清单合并
冲突，与 AGENTS §11 登记的 `STATUS_ENTRYPOINT_NOT_FOUND` 同族。
**仍未验证**：干净机器上的安装/卸载、`installer-hooks.nsh` 是否生效、自动更新全链路（需签名产物 + Release）。
详见 `evidence/E-tauri-build.md`。

---

## F · `PENDING_CREDENTIALS` 生命周期

1. **落盘成功后不一定删**：5 条落盘路径里 3 条删（`Persisted` :1759、`Stale` :1765、`code == -1` 对账成功 :1728，
   后者仅在 `persisted` 为真时删）、2 条不删（`LiveAction::Adopt` :1654-1677、`rt.is_empty()` 吊销 :1574-1593）。
   不删的两条**是对的但没写理由**：它们的 `upsert_account` 是 `let _ =`（错误被忽略），这时删缓存会精确复现
   issue #202（交出已被服务端消耗的旧 RT）。建议补一行注释，**建议不改代码**。
2. **重登会清**（overlay 的代次校验 → forget），本轮新增用例钉住；**切号不经过这条路径**（不影响）；
   **删除账号无清理钩子 → 条目留到进程退出**（`account::delete_account` 不碰该表；全仓只有 refresh.rs 能碰它）。
3. **上界 = 每个账号身份 1 条**（HashMap insert 覆盖，键 = `id` 优先回退 `uid`），与调用次数无关。

新增两条用例（`refresh.rs` 测试模块末尾）：
`pending_credentials_do_not_survive_a_relogin`、`pending_credentials_are_bounded_to_one_entry_per_account`（20 次失败后仍 1 条）。
定级：删除账号残留 = **低**（不增长、不误用、进程退出即消失）。
详见 `evidence/F-pending-credentials.md`。

---

## G · Docker / npm 5 平台包 / companion：评估

三者**都属于交付范围**（`docs/docker.md` 存在 + AGENTS 第 9 节长期例外；npm 5 平台包在发布矩阵里；
companion 是 `bundle.externalBin`），但都不属于"每轮本机构建"的范围。
- **Docker**：缺 docker 守护进程（唯一硬阻塞）+ 拉 `node:22-bookworm-slim`/Rust 镜像 + apt 装依赖 + 首次 release 编译。
  起守护 ≈2 分钟，全流程 10–20 分钟。本轮未做。
- **npm 5 平台包**：结构齐（5 个平台包 + `install.js` 查表 + `WB_SHIFT_BINARY` 离线覆盖），缺的是**各平台二进制**：
  本机只能产 `win32-x64`（≈3–5 分钟 release 编译 server），其余 4 个必须借对应 runner。
- **companion**：构建链本轮已跑通一半（`companion-runtime` externalBin 已产出）；**运行时验证**需要真实桌面会话，
  且本机 `cargo test -p workbuddy-shift-desktop` 受 `STATUS_ENTRYPOINT_NOT_FOUND` 限制（AGENTS §11 已登记）。
详见 `evidence/G-other-forms.md`。

---

## 新发现缺陷（本轮）

### 1. 【低】死测试文件：`crates/wb-shift-core/src/modules/vscode_session_sync/tests/exec.rs`（4 个 `#[test]` 从不编译）

- 最小复现：`grep -rn 'tests/exec.rs' crates/` → 无任何引用；`vscode_session_sync/mod.rs:63-77` 的 `mod tests`
  只 `include!` 6 个文件，**没有 exec.rs**；收集清单里没有任何 `tests::exec::` 前缀；
  `python evidence/scan-dead-test-fragments.py` 对 136 个 `src/**/tests/*.rs` 做挂载解析，唯一"无挂载"的就是它。
- 为什么一直没被发现：它的 4 个用例与 `tests/restore.rs` **同名**，按裸函数名比对会被 restore.rs 的 4 条掩盖。
- 已经腐坏（证明它会继续腐坏）：`restore.rs` 有 R6-07 补的 `ns: Some(…VSCode.namespace())`，`exec.rs` 没有；
  `git log` 上 `restore.rs` 有 `8677523 feat(r6-07,r6-08)`，`exec.rs` 没有。
- 影响面：**覆盖率没有损失**（4 条同名用例由 restore.rs 实际执行），风险是"看到 exec.rs 以为有覆盖"或"只改它以为生效"。
- 修法：按 AGENTS 第 7 节先证明无引用、再进回收站删除（本轮**未删**，只报告）。

### 2. 【中】`result-notice.ts` 的 `sessionSync` 整块零覆盖（变异空转）

- 最小复现：把 `result-notice.ts:182` 的 `if (syncErrors.length > 0)` 改成 `if (syncIssues.length > 0)`
  （即"跳过也报成 error"）→ `pnpm exec vitest run src/components/switch-account-dialog/result-notice.test.ts`
  **15 passed / 0 failed**。
- 影响面：同步成功数 / 跳过数 / 失败数、跳过与失败合并提示、`needsRecovery`、"没收到同步结果"的 warning
  全部没有断言。这类回归用户直接可见（"跳过的被报成失败"会让人以为丢了数据）。
- 建议：照归档块那组用例补 3 条（只有 skipped → warning；有 errors → error 且带会话标识；`requestedSync && !syncReport` → warning）。

### 3. 【中】`perf_r10` 三条用例缺样本时**静默 return**：`--ignored` 会跑出"3 passed"却什么都没做

- 位置：`session_groups/tests/perf_r10.rs:63-66`、`:246-249`、`:435-438`。
- 最小复现：`cargo test -p wb-shift-core --lib r10_ -- --ignored`（不给 `R10_SAMPLE`）→ 三条全绿，实际零工作。
- 对比：`content.rs::r10_sample_meta_rewrite_diff_rate` 用的是 `.expect("缺少 WB_SAMPLE_PATH")`，**硬失败**，是对的写法。
- 影响面：任何"跑了 ignore 用例就算验过"的结论都不可信（上一轮 QA 自述"6 个用例未执行"正是这种状态）。
- 建议：改成 `panic!`（与 content.rs 对齐），或至少让退出码非 0。

### 4. 【低-中】测试源码里硬编码本机绝对路径

- 位置：`session_groups/tests/perf_r10.rs:37`
  `PathBuf::from("C:/Users/<用户名>/AppData/Local/Temp/wb-sample/<真实会话 id>.jsonl")`
  （为避免二次扩散，本报告隐去用户名与那段会话 id；原文在该行可见）。
- 违反 `AGENTS.md` 第 8 节「不要在测试、脚本或文档里写真实账号、路径、token 示例；用 `example.com` 与临时目录」。
- 影响面：① 别人机器上该路径不存在 → 恒空转（缺陷 #3 的放大器）；② 把开发机的临时样本路径与一个真实会话 id 写进了仓库。
- 建议：删掉回退分支，只认 `R10_SAMPLE`。

### 5. 【低】windows-gnu 链接告警：`.rsrc merge failure: multiple non-default manifests`

- 复现：`pnpm run tauri build --debug --no-bundle`（两次都出现）。
- 影响面：与 AGENTS §11 已登记的 `cargo test -p workbuddy-shift-desktop` → `STATUS_ENTRYPOINT_NOT_FOUND`
  是同一族（comctl32 v6 清单）。产物仍生成、安装包仍产出，但"GNU 产物在部分机器启动即失败"的根因还在；
  CI 用 msvc/macOS 规避。本轮只记录，不修。

### 6. 【低】`PENDING_CREDENTIALS`：删除账号不清理；两条落盘路径不 forget 但无注释

见 F 节。前者只占内存到进程退出（每账号 ≤1 条、不误用）；后者当前正确、缺一行注释防后人误改。

### 7. 【信息】`tauri build` 会重写 `crates/companion-desktop/permissions/**` 共 12 个文件（仅 LF→CRLF）

内容零差异（`git diff --numstat` 为空），已复原。记录在案，避免下次有人把 EOL 变化当成真改动提交。

---

## 空转 / 弱断言清单（必须明确）

- **空转（1 条）**：R1 —— `result-notice.ts` 的 `sessionSync` 分支零覆盖（缺陷 #2）。
- **假绿（4 条）**：`perf_r10` 三条 + `evidence_ownership_boundary_numbers` 在缺环境变量时静默 return（缺陷 #3）。
- **只锁形状（3 条）**：`add-linked-session-dialog.test.ts` 的 `SessionUsageAttributionNote` 三条 `toContain`
  静态文案断言——不验证行为，但这是设计意图（弹窗关闭时无法渲染整窗，文件头已说明），用于锁 R6-08 措辞。
- **无覆盖的导出（2 个）**：`legacy-import-state.ts` 的 `LEGACY_CLASS_LABEL` / `LEGACY_CLASS_TONE` 没有任何用例引用，
  改文案/色调不会红。

---

## 门禁（原始退出码）

```
cargo fmt --all -- --check                                    → EXIT 0
cargo clippy -p wb-shift-core --all-targets -- -D warnings    → EXIT 0
cargo test -p wb-shift-core                                   → EXIT 0
    lib: 1975 collected / 1969 passed / 6 ignored            （1973 + 本轮新增 2 条）
    tests: cli_auth_sync_e2e 5 passed / encrypted_export_sandbox 1 / token_stats_sandbox 1
pnpm test                                                     → 107 files / 1152 tests passed
pnpm run lint                                                 → EXIT 0（9 warnings，= 基线，棘轮未放宽）
node scripts/check-structure.mjs                              → PASS（94 个 >500 行文件与豁免表一致）
```

未跑并说明原因：
- `cargo test -p wb-shift-server`：**未改生产代码**（只加测试 + 改文档），team-lead 的条件未触发。
- `cargo test -p workbuddy-shift-desktop`：Windows GNU 下启动即 `STATUS_ENTRYPOINT_NOT_FOUND`（AGENTS §11 已登记），本轮用 `tauri build --debug` 做了编译级验证。
- macOS/Linux 编译与测试、Docker 镜像、npm 4/5 平台包：见 D/G 节，本机不具备条件。
