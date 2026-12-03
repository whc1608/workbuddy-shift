# D · 跨平台：可行性评估（只做评估，不装大件）

## 本机现状（实测）

```
$ rustup target list --installed
aarch64-apple-darwin
x86_64-pc-windows-gnu          ← 宿主（-windows-gnu，不是 msvc）

$ rustup toolchain list
stable / 1.95 / 1.98.1 / 1.100.1   （全部 x86_64-pc-windows-gnu）

$ docker version
Client 29.7.2（windows/amd64）    Server: 
$ docker info
failed to connect to the docker API at npipe:////./pipe/docker_engine …
the system cannot find the file specified        ← 守护进程没起
```

## 尝试 1：装 Linux target → **失败（镜像 404）**

```
$ rustup target add --toolchain stable-x86_64-pc-windows-gnu x86_64-unknown-linux-gnu
info: downloading component rust-std
error: component download failed for rust-std-x86_64-unknown-linux-gnu:
  could not download file from
  'https://mirrors.tuna.tsinghua.edu.cn/rustup/dist/2026-09-03/rust-std-1.98.1-x86_64-unknown-linux-gnu.tar.xz':
  http request returned an unsuccessful status code: 404
```

即：本机配置的 rustup 镜像是清华 TUNA，它的 `dist/2026-09-03/` 下**没有** `rust-std-1.98.1-x86_64-unknown-linux-gnu`
（该日期只是 1.98.1 的一个可用日期，不是所有目标都在）。**没有 std 就没法 `cargo check`**。

即便装上 std，`cargo check -p wb-shift-core --target x86_64-unknown-linux-gnu` 也过不去：依赖树里有
`rusqlite`（bundled SQLite，C）、`ring`/`aws-lc`（C/汇编）、可能还有 `zbus`（Linux-only，靠 `#[cfg]` 开关），
它们的 build script 需要**面向 Linux 的 C 交叉工具链与 Linux libc**，本机 mingw64 只有面向 Windows 的 gcc。
所以这条路是"两步都缺"，不是"只差一次下载"。

## 尝试 2：macOS target 已装，但 `cargo check` 失败（缺 C 交叉工具链）

```
$ cargo check -p wb-shift-core --target aarch64-apple-darwin
  --- stderr
  error occurred in cc-rs: failed to find tool "cc": program not found
  (see https://docs.rs/cc/latest/cc/#compile-time-requirements for help)
```

Rust 侧能编到 `rusqlite` 的 build script，然后卡在 `cc-rs` 找不到面向 darwin 的 `cc`（没有 macOS SDK /
clang 交叉配置）。**不能**用 `-Z build-std` 或装 Xcode 绕过——Windows 上不存在合法的 macOS SDK 分发。

## 结论

| 平台 | 本机能否做编译检查 | 依据 |
| --- | --- | --- |
| Windows x86_64 (gnu) | ✅ 全量（本报告所有门禁都在这个 target 上） | 宿主 |
| Linux x86_64 / arm64 | ❌ **本机做不了**，需 CI（ubuntu runner） | rust-std 镜像 404 + 无 Linux C 工具链 |
| macOS arm64 / x64 | ❌ **本机做不了**，需 CI（macos runner） | `cc-rs: failed to find tool "cc"`，无 macOS SDK |

**因此"跨平台未编译未测试"这条本轮没有消除，只是把原因钉死了**：不是"没试"，而是本机在这两个平台上
连 `cargo check` 的最前置条件（target std / 交叉 C 工具链）都不具备，且补齐需要联网装新工具链（被本轮
成本约束排除）。真正的覆盖只能来自 `.github/workflows/test.yml` 的三平台 runner（`docs/DEVELOPMENT.md`
的 CI 矩阵已声明 core/companion 在三平台跑、Linux/Windows job 各跑对应 cfg 的 clippy）。

## 附带发现（与跨平台直接相关）

- 未被本机覆盖的 cfg 分支数量是**可量化**的：见 `A-37-diff-answer.md`，`wb-shift-core` 有 **33 条**
  `#[test]` 因平台 cfg 在本平台不编译（12 条 `unix`、14 条 `macos`、3 条 Linux、2 条 `target_os="linux"`、
  1 条 `not(windows)`、1 条父模块级 `linux_keyring`）。这些正是"CI 必须跑"的具体清单——只要 CI 在
  macOS/Linux 上跑同一份代码，它们会被收集到；我在本机无法替它们求证。
