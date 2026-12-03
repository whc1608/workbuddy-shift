# E · `tauri build`：能不能产出安装包

## 前置条件逐项核对（读 `docs/DEVELOPMENT.md` 发布章节 + `src-tauri/tauri.conf.json`）

`tauri.conf.json` 的 `bundle`：`active: true`、`targets: "all"`、`createUpdaterArtifacts: true`、
`externalBin: ["binaries/companion-runtime"]`、`windows.nsis.installerHooks: nsis/installer-hooks.nsh`。

| 前置条件 | 状态 | 证据 |
| --- | --- | --- |
| `dist/`（前端，`rust-embed`/Tauri 都要） | ✅ 已生成 | `pnpm run build:desktop` → `dist/`（20.93s） |
| `src-tauri/binaries/companion-runtime-<target>.exe` | ✅ 已生成 | `companion-runtime-x86_64-pc-windows-gnu.exe`，8,855,566 B |
| 图标（`bundle.icon` 5 个 + nsis installerIcon） | ✅ 齐 | `src-tauri/icons/{32x32,128x128,128x128@2x}.png, icon.icns, icon.ico` |
| `nsis/installer-hooks.nsh` | ✅ 在仓库里 | `src-tauri/nsis/` |
| `makensis` | ✅ **不需要手装**：Tauri 自己下到 `%LOCALAPPDATA%\tauri\NSIS`（`Bin/`、`Contrib/`、`COPYING` 都在） | 构建日志 `Running makensis to produce …` |
| `TAURI_SIGNING_PRIVATE_KEY`（自动更新签名） | ❌ **未设置**（本机密钥在 `~/.workbuddy-shift/workbuddy-shift-updater.key`，按 AGENTS §8「不读取密钥」本轮不取） | 见下面的错误 |

## 试跑 1：`--no-bundle`（只出 exe） → **成功**

```bash
pnpm run tauri build --debug --no-bundle
# Finished `dev` profile [unoptimized + debuginfo] target(s) in 3m 50s
# Built application at: D:\wb-shift-r13\p5-qa\target\debug\workbuddy-shift-desktop.exe
```
产物：`target/debug/workbuddy-shift-desktop.exe`，252,867,891 B（debug 未剥离符号，属正常）。

一条真实 warning（不是失败）：
```
warning: linker stderr: … ld.exe: .rsrc merge failure: multiple non-default manifests
  = note: `#[warn(linker_messages)]` on by default
```
这是 **windows-gnu 独有的资源清单合并冲突**，与 `AGENTS.md` 第 11 节登记的
`cargo test -p workbuddy-shift-desktop` → `STATUS_ENTRYPOINT_NOT_FOUND`（comctl32 v6 清单）是同一族问题：
mingw ld 把两个非默认 manifest 合并失败时只会告警，产物仍能生成，但清单可能不是期望的那一份。
它不影响安装包产出，**影响的是"GNU 产物在部分机器上启动即失败"这一已知限制**（CI 用 msvc/macOS 规避）。

## 试跑 2：`--bundles nsis`（真出安装包） → **安装包产出了**，卡在签名

```bash
pnpm run tauri build --debug --bundles nsis
```
```
Compiling workbuddy-shift-desktop … Finished `dev` profile in 7.68s
   Info Patching …workbuddy-shift-desktop.exe with bundle type information: nsis
   Info Target: x64
   Running makensis to produce …\target\debug\bundle\nsis\WorkBuddy Shift_0.7.4_x64-setup.exe
   Finished 1 bundle at:
       D:\wb-shift-r13\p5-qa\target\debug\bundle\nsis\WorkBuddy Shift_0.7.4_x64-setup.exe (30.59 MiB)

A public key has been found, but no private key. Make sure to set `TAURI_SIGNING_PRIVATE_KEY` environment variable.
      Error A public key has been found, but no private key. …
[ELIFECYCLE] Command failed with exit code 1.
```

产物实测存在：

```
$ ls -la target/debug/bundle/nsis/
-rwxr-xr-x  32076929  WorkBuddy Shift_0.7.4_x64-setup.exe     ← 30.59 MiB
```

## 结论

| 问题 | 答案 |
| --- | --- |
| `tauri build` 能编译出桌面可执行文件吗 | **能**（`--no-bundle` 3m50s 成功） |
| 能产出 NSIS 安装包吗 | **能**，30.59 MiB 的文件已在磁盘上 |
| 为什么命令最后仍以 exit 1 结束 | 只有**自动更新签名**这一步：`createUpdaterArtifacts: true` 要求 `TAURI_SIGNING_PRIVATE_KEY`，仓库里只配了公钥。缺的是密钥，不是能力 |
| 要多久能补 | 设置 `TAURI_SIGNING_PRIVATE_KEY`（+ `_PASSWORD`）即从 CI secrets 或本机密钥注入；本机若能读 `~/.workbuddy-shift/workbuddy-shift-updater.key` 则是秒级。按 AGENTS §8 本轮不读该密钥 |
| 仍未验证 | 安装包在**干净机器**上的安装/卸载、`installer-hooks.nsh` 是否真的生效、安装后的自动更新全链路（下载 → 验签 → 替换 → 重启）。这些需要签名产物 + Release，属发版/验收流程（`release-smoke.yml`），不是本机 QA 能闭环的 |

## 构建副作用（已复原）

`tauri build` 会重写 `crates/companion-desktop/permissions/**` 共 12 个文件。实测：
**内容完全一致，只有行尾从 LF 变成 CRLF**（`git diff --numstat` 为空、`git diff <file>` 无输出），
不影响仓库契约，已 `git checkout -- crates/companion-desktop/permissions` 复原。
两次构建后工作树都干净（`git status --short` 只剩本轮有意改动）。
