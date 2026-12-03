# F · `PENDING_CREDENTIALS` 生命周期审计

审计对象：`crates/wb-shift-core/src/modules/refresh.rs`（行号按本轮改动后）。
数据结构：`static PENDING_CREDENTIALS: OnceLock<Mutex<HashMap<String, PendingCredentials>>>`（:1296），
键 = `account_identity(account)`（`:716`，`id` 优先、回退 `uid`）。
只有三个入口：`remember_pending_credentials`（:1308）、`forget_pending_credentials`（:1321）、
`overlay_pending_credentials`（:1331，内部也会 forget）。持锁从不跨 `await`（`pending_credentials_store` :1303 的注释，
用 `locks::recover` 是 AGENTS.md 允许的"可重建缓存"那一类）。

## Q1 落盘成功后是否**一定**删除？——不是，5 条落盘路径里 3 条删、2 条不删

| # | 落盘路径 | 位置 | 是否 forget | 判定 |
| --- | --- | --- | --- | --- |
| 1 | `WriteBack::Persisted`（正常写回成功） | :1759-1763 | ✅ | 正确 |
| 2 | `WriteBack::Stale`（盘上已换另一代，本次不写） | :1765-1770 | ✅ | 正确（盘上是新一代，缓存对不上就该丢） |
| 3 | `code == -1` 传输未知 → 本地对账成功 | :1719-1739 | ✅ 但只在 `persisted == true` 时 | 正确（写不进去时保留，下面还会再试写回） |
| 4 | `LiveAction::Adopt`（live 是明文且更新 → 回填账号库并 `upsert_account`，:1656） | :1654-1677 | ❌ 不删 | **保守但正确**，见下 |
| 5 | `rt.is_empty()` 吊销分支（写 `needs_relogin` + `upsert_account`，:1587） | :1574-1593 | ❌ 不删 | 同上 |

### 为什么 4、5 不删是"保守正确"，而且**不该**顺手补 forget

缓存的有效条件是 `account.refresh_token == pending.consumed_refresh_token`（:1347）。这两条路径写盘的都是
**另一代**凭据：adopt 写 live 里的更新一代，吊销分支写"原凭据 + 需要重登"标记。下面对该账号的任何一次
刷新调用都会在 `overlay_pending_credentials` 里走到 `!already_new` → forget（:1353-1355）。

而如果在这两处补 `forget`，会引入一个精确的回归：两条路径的 `upsert_account` 都是 `let _ = …`
（:1587、:1656，错误被忽略）。一旦这次写盘失败，盘上仍是"已被服务端消耗的旧代"，而缓存已经被丢掉 ——
下一次调用就会拿旧的 refresh token 去换，账号直接变成 `needs_relogin`。这正是 issue #202 第一轮要修的
那个 bug。所以"只在确认盘上确实是新一代时才删"是对的。

**问题在于代码里没有一行注释说明这个取舍**（#1/#2/#3 都有注释，4/5 没有）。建议补一行
`// 这里刻意不 forget：写盘可能刚失败，缓存是唯一还握着新一代的地方（见 #202）`。
这是"可读性/防回归"建议，不是缺陷，本轮**没有改生产代码**。

## Q2 账号删除 / 切号 / 重登后会不会残留？

| 事件 | 结果 | 证据 |
| --- | --- | --- |
| 重登（同 UID 新令牌） | **会清**：下一次调用 overlay 发现 `current_rt` 既不是被消耗的旧代、也不是缓存里的那代 → forget | :1347-1357；本轮新增用例 `pending_credentials_do_not_survive_a_relogin` 钉住 |
| 切号 | 不清，也**不需要**清：切号写回走 `auth_file/sync.rs` 的 `credentials.lock`，与 `PENDING_CREDENTIALS` 无关；条目留在原账号身份下，下次对该账号刷新时按代次判定 | `grep -rn PENDING_CREDENTIALS crates/` 只有 refresh.rs 命中 |
| **账号被删除** | **残留到进程退出**（没有任何清理钩子） | `account::delete_account`（`account/store.rs:135`）不碰 `PENDING_CREDENTIALS`；该 static 是 refresh.rs 私有，外部无法清 |

对"删除账号后残留"的定级：**低**。理由三条，都要写清：
1. 不会无限增长：Map 键是账号身份，**每账号最多 1 条**（见 Q3），一条几百字节；
2. 不会交出过期凭据：残留条目只有在"调用方手里的 RT == 那条被消耗的 RT"才生效（:1347），
   删号后重新登录的账号拿到的是新 RT，必然对不上；
3. 进程退出即消失（不落盘、不进诊断协议，:1279 注释）。
唯一真实成本是"用户在长跑进程里删过账号且那次落盘失败过"时，进程内存里留一条死数据。

## Q3 多账号长期运行，条目数量上界是多少？

**每个账号身份最多 1 条**（`HashMap::insert` 整条覆盖，:1317），**不是每次调用新增**。
因此上界 = 本进程内"曾发生续期成功但落盘失败"的**不同账号身份数**，与调用次数、保活轮次无关。

本轮新增用例（`crates/wb-shift-core/src/modules/refresh.rs`，`#[cfg(test)] mod tests` 末尾）：

- `pending_credentials_are_bounded_to_one_entry_per_account`：同一账号连续 20 次落盘失败 → 表里仍只有 1 条，
  且值是最后一次（`consumed-19`，防止用更旧的一代去对账）；另一个账号是另一条，互不覆盖。
- `pending_credentials_do_not_survive_a_relogin`：落盘失败留下 AT2/RT2 后模拟重登 → `overlay` 返回 false、
  账号字段一个都不改、**条目被删除**。

```
$ cargo test -p wb-shift-core --lib pending_credentials
running 3 tests
test modules::refresh::tests::pending_credentials_do_not_survive_a_relogin ... ok
test modules::refresh::tests::pending_credentials_are_bounded_to_one_entry_per_account ... ok
test modules::refresh::tests::pending_credentials_are_reused_after_persist_failure ... ok
test result: ok. 3 passed; 0 failed
```

（原有用例 `pending_credentials_are_reused_after_persist_failure` 只覆盖"一次失败 + 紧接着的第二次调用"，
正是上一轮 QA 说的"只读了单次调用用例"。新增两条补的是失效条件与上界。）

## 结论

- 无界增长：**不存在**（每账号 1 条，与调用次数无关）。
- 交出过期凭据：**未发现**路径（代次校验 `current_rt == consumed_refresh_token` 是唯一生效条件，三个分支
  都有覆盖）。
- 筛出的唯一真实缺口：**删除账号不清理条目**（低危，只占内存到进程退出）+ **adopt/吊销两条落盘路径
  不 forget 但缺注释**（当前正确，防后人误改）。
- 未改生产代码，因此 `cargo test -p wb-shift-server` 与 `check-structure` 的额外要求只受"文档行数"影响：
  `refresh.rs` 从 5592 → 5686 行，已同步 `docs/ARCHITECTURE.md` 的豁免表，`node scripts/check-structure.mjs` PASS。
