# C · 6 个 `#[ignore]` 用例：能不能跑、跑了会怎样

环境（每条都在本工作树、`CARGO_TARGET_DIR=D:/wb-shift-r13/target-p5`）：
`export PATH="/d/Rust/cargo/bin:/d/mingw64/bin:/c/Program Files/Git/usr/bin:$PATH"`

## 总表

| 用例 | 需要什么输入 | 本机能跑吗 | 实跑结果 |
| --- | --- | --- | --- |
| `codebuddy_ide_session::tests::evidence_ownership_boundary_numbers` | **不需要真实数据**：自己造合成沙箱（jsonl + sqlite），只要 `R10_02B_EVIDENCE_HOME` 指一个可写空目录 | **能** | ✅ **通过**（0.28s，6 组断言全绿） |
| `storage::tests::bench::storage_bench_before_after` | **不需要真实数据**：`std::env::temp_dir()` 下自建 20,301 个文件的合成树 | **能** | ✅ **通过**（49.77s，产出真实毫秒数） |
| `codebuddy_ide_session::tests::content::r10_sample_meta_rewrite_diff_rate` | `WB_SAMPLE_PATH` → 真实 41 MB 会话正文 `.jsonl`（文件名必须是会话 id） | **不能**（无样本；且我不读真实用户数据） | 未跑。缺 `WB_SAMPLE_PATH` 时**硬失败**（`.expect`），不会假绿 |
| `session_groups::tests::perf_r10::r10_real_sample_acceptance` | `R10_SAMPLE` → 真实 41.2 MB / 17,393 行正文 | **不能** | 未跑；**缺样本时静默 return（假绿）**，见"新发现" |
| `session_groups::tests::perf_r10::r10_list_perf_evidence` | 同上（1170 成员组，冷/热两次量测） | **不能** | 未跑；同上假绿 |
| `session_groups::tests::perf_r10::r10_cost_breakdown` | 同上（拆 解析/摘要/遮蔽/二次摘要 各占多少） | **不能** | 未跑；同上假绿 |

## 实跑记录

### 1) `evidence_ownership_boundary_numbers`（本机跑通，**证明它不需要真实样本**）

```bash
SBX="D:/wb-shift-r13/p5-qa/delivery/qa-r13/evidence/sbx-r10-02b"
R10_02B_EVIDENCE_HOME="$SBX" cargo test -p wb-shift-core --lib -- \
  --ignored evidence_ownership_boundary_numbers --nocapture --test-threads=1
```

```
running 1 test
test modules::codebuddy_ide_session::tests::evidence_ownership_boundary_numbers ...
codebuddy-cli input tokens（账号 A = 3c2b1a0f9e8d7c6b5a4938271605f4e3）
  0 复制前                            A=   285000  B=        0  合计=   285000
  1 复制后（有边界）                    A=   285000  B=   400000  合计=   685000
  1b 复制后（移走索引 = 无边界）          A=    75000  B=   610000  合计=   685000
  2 迁移后（有边界）                    A=   285000  B=   430000  合计=   715000
  2b 迁移后（移走索引 = 无边界）          A=        0  B=   715000  合计=   715000
ok          （test result: ok. 1 passed; 0 failed; 0 ignored）
```

它自己造 `.codebuddy/projects/*.jsonl` + `codebuddy.db` + 归属索引，**不碰真实账号/客户端数据**
（这也是它跑得通的原因：断言里的 285000/400000 等数字全部来自它自己写进去的合成记录）。

**建议（不擅自改）**：这个 `#[ignore]` 已经过时——它既不需要真实样本，也不需要人工判读，属于可以进 CI 的
普通回归。要么去掉 `#[ignore]` 并让它默认用 `std::env::temp_dir()` 自建 home（现在缺 `R10_02B_EVIDENCE_HOME`
时会静默 return，去掉 ignore 也不会失败，等于白跑），要么把它改名成 `..._evidence` 明确"手动档"。

### 2) `storage_bench_before_after`（本机跑通，产出真实数字）

```bash
cargo test -p wb-shift-core storage_bench_before_after -- --ignored --nocapture --test-threads=1
```

```
=== storage bench ===
合成树：20301 个文件（46 个账号目录 × 400 + 受保护/可清理目录 + 60 个会话）
改造前一屏（总览 + 会话资产 + 回收站，会话树走 2 遍）:
  耗时 2658 ms · 整树遍历 6 次 · 走盘 21383 个文件
改造后一屏（同一份快照）:
  耗时 967 ms · 整树遍历 3 次 · 走盘 1543 个文件
  计入总量的文件 20303 个（差额 = 受保护项从缓存读到的 19300 个，不走盘）
  快照阶段耗时：{"catalogMs":46,"probeMs":813,"sessionsMs":95,"totalMs":956,"trashMs":0}
改造后二次进入（纯缓存，只做 JSON 装配 + 进程探测）：0 ms
  （`client_running` 进程探测本身约 921 ms，两次测量都已计入，不是本次收益）
相对改造前：64% 更快（按一屏耗时）；走盘文件数 93% 更少
ok          （test result: ok. 1 passed; finished in 49.77s）
```

- 它到底做什么（读源码 `storage/tests/bench.rs`）：在临时目录建"46 个账号 UUID 目录 × 400 文件 + 受保护大目录
  (binaries/plugins/blobs) + 快扫目录(logs/traces) + 60 个会话(正文/附属/工具结果/artifact 索引)"的合成树，
  然后**同一进程内**对比 `edf31ff` 的读法（每屏 6 次整树遍历）与现在的快照读法（3 次），每口径跑 3 次取最小值。
- 除耗时外还断言口径一致性：`protectedPending == false`（必须跑在稳态）、回收站三个面（总览卡/分类行/接口）
  必须同一个数字、二次进入必须 `cached == true`、走盘数必须更少、计入总量文件数不得少于夹具真实文件数。
- 它**只打印毫秒数、不做性能阈值断言**（不同机器绝对值不可比），所以跑通不等于"性能达标"，只等于"路径没坏"。
- 临时目录自己清理（`remove_dir_all(&base)` 在函数末尾），跑完 `Temp/wb-storage-bench-*` 无残留。

### 3) 三个 `perf_r10` + 一个 `content` 真实样本用例：需要什么样的样本、怎么跑

需要的样本：**一份真实会话正文 `.jsonl`**，`r10_real_sample_acceptance` 的口径写死为
"41.2 MB / 17,393 行"，文件名 = 会话 id（`<sessionId>.jsonl`）。三条 perf 用例共用同一份
（`r10_list_perf_evidence` 还会按 1170 个成员建组），所以样本要足够大，否则 1.5× 验收线量不出来。
从哪来：用户自己客户端的 `~/.codebuddy/projects/<workspace>/<id>.jsonl`（或 IDE 对应的数据根）。
**本轮不伪造样本**——伪造的 41 MB 行结构和真实正文的分布不同，`97.5% / ≤1%` 这两个差异率会失去意义。

有样本后一条命令（在仓库根）：

```bash
# 三类 perf 证据（互相独立，可分别跑）
R10_SAMPLE="<样本目录>/<sessionId>.jsonl" \
  cargo test -p wb-shift-core --lib r10_ -- --ignored --nocapture --test-threads=1

# 差异率（另一份契约，独立环境变量；缺变量会直接 panic，不会假绿）
WB_SAMPLE_PATH="<样本目录>/<sessionId>.jsonl" \
  cargo test -p wb-shift-core --lib r10_sample_meta_rewrite_diff_rate -- --ignored --nocapture
```

`perf_r10.rs` 的三个用例还有一条**写死的回退路径**（`sample_path()`）：
`C:/Users/<用户名>/AppData/Local/Temp/wb-sample/<真实会话 id>.jsonl`（本报告隐去用户名与会话 id，
原文在 `perf_r10.rs:37`）。本机该目录存在但为空，所以
`sample_path()` 返回 `None`，三条用例直接 return（假绿）。这条硬编码见"新发现"。
