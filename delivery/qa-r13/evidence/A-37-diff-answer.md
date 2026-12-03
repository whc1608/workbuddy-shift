# A · 37 条差额的确定答案

## 结论（数字闭合）

| 量 | 值 | 取法 |
| --- | --- | --- |
| `#[test]` / `#[tokio::test]` 属性数（`crates/wb-shift-core/`） | **2017** | `grep -rn --include=*.rs -E '#\[(test\|tokio::test)' crates/wb-shift-core/` 行数 |
| 其中在集成测试 target（`crates/wb-shift-core/tests/*.rs`） | 7 | 同上，限 `tests/` |
| 其中在 `src/` | **2010** | 2017 − 7 |
| `cargo test -p wb-shift-core --lib -- --list` 实际收集 | **1973** | `evidence/core-lib-collected.txt` |
| `cargo test -p wb-shift-core --all-targets -- --list` 实际收集 | **1980** | `evidence/core-alltargets-collected.txt` |
| **差额（src 属性 − lib 收集）** | **37** | 2010 − 1973 |
| 差额（2017 属性 − 1980 全 target 收集） | **37** | 同样的 37，两条路径一致 |

37 条的归类（互斥且穷尽）：

| 类 | 条数 |
| --- | --- |
| `#[cfg(unix)]`（Windows 不编译） | 12 |
| `#[cfg(target_os = "macos")]` | 14 |
| `#[cfg(not(any(target_os = "macos", target_os = "windows")))]`（= Linux） | 3 |
| `#[cfg(target_os = "linux")]` | 2 |
| `#[cfg(not(target_os = "windows"))]` | 1 |
| 父模块声明处 cfg 门控（属性本身没有 cfg） | 1 |
| **在从未被编译的文件里（`vscode_session_sync/tests/exec.rs`）** | **4** |
| 合计 | **37** |

7 条集成测试属性不属于差额：`--all-targets` 收得到，只有 `--lib` 收不到。

## 唯一一条真缺陷：`tests/exec.rs` 是死副本

- 位置：`crates/wb-shift-core/src/modules/vscode_session_sync/tests/exec.rs`（240 行，4 个 `#[test]`）
- 证据：
  - `mod.rs:63-77` 的 `mod tests` 只 `include!` 了 `fixtures/index_state/liveness/sync/overwrite/restore` **6 个**文件，**没有 exec.rs**；
  - 全仓 `grep -rn 'tests/exec.rs'` 无引用，也没有 `#[path]` 指向它；
  - `mod.rs:48` 的 `mod exec;` 解析到生产代码 `vscode_session_sync/exec.rs`，与 `tests/exec.rs` 无关；
  - 收集清单里没有任何 `tests::exec::` 前缀（`grep -c "tests::exec::" evidence/core-lib-collected.txt` = 0）；
  - 独立扫描脚本对 136 个 `src/**/tests/*.rs` 片段做挂载解析，唯一「无挂载」的就是它
    （`evidence/scan-dead-test-fragments.py`）。
- 为什么以前没被发现：4 个用例与 `tests/restore.rs` **同名**（`index_written_before_baseline_commit_settles_identical`、
  `already_applied_does_not_rewrite_existing_message_files`、`restore_dir_reports_failure_with_backup_path`、
  `rollback_index_reports_failure_with_backup_path`），裸函数名比对时被 restore.rs 的 4 条掩盖。
- 已经出现漂移（证明它会腐坏）：`diff` 显示 restore.rs 有 R6-07 补的
  `ns: Some(crate::modules::usage_origin::IdeClientSource::VSCode.namespace())`，exec.rs 没有。
  `git log` 上 restore.rs 有 `8677523 feat(r6-07,r6-08)` 这次提交，exec.rs 没有。
- 覆盖影响：**这 4 个用例在 restore.rs 里仍在跑**，所以当前覆盖率没有损失；风险是「看到 exec.rs 里的测试
  以为有覆盖」或「只改 exec.rs 以为生效」。严重度：低（死代码 / 维护陷阱），修法是把 exec.rs 删除（按
  AGENTS.md 第 7 节先证明无引用并走回收站），或与 restore.rs 合并。

## 复现命令

```bash
export PATH="/d/Rust/cargo/bin:/d/mingw64/bin:/c/Program Files/Git/usr/bin:$PATH"
export CARGO_TARGET_DIR=D:/wb-shift-r13/target-p5
EV=delivery/qa-r13/evidence

cargo test -p wb-shift-core --lib -- --list 2>$EV/lib-list.stderr.txt \
  | grep -E ': test$' | sed 's/: test$//' | sort > $EV/core-lib-collected.txt          # 1973
cargo test -p wb-shift-core --all-targets -- --list 2>$EV/core-alltargets-list.stderr.txt \
  | grep -E ': test$' | sed 's/: test$//' | sort > $EV/core-alltargets-collected.txt    # 1980

node $EV/diff37.mjs crates/wb-shift-core $EV/core-lib-collected.txt $EV/diff37-core-lib.json
node $EV/classify37.mjs $EV/diff37-core-lib.json $EV/A-diff37-classification.md
python $EV/scan-dead-test-fragments.py
```

配对的 `comm` 命令可验证 7 条集成测试：

```bash
comm -13 $EV/core-lib-collected.txt $EV/core-alltargets-collected.txt   # 恰好 7 条，全部来自 tests/*.rs
```
