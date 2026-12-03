# G · Docker / npm 5 平台包 / companion 悬浮窗：只做评估

## 三者在本轮是否属于交付范围

读 `docs/DEVELOPMENT.md`（发布矩阵）+ `AGENTS.md` 第 9 节登记 + `docs/docker.md`：

| 形态 | 是否交付物 | 依据 |
| --- | --- | --- |
| Docker（headless webui） | **是**，长期形态；但只在 CI/发版流程里构建 | `docs/docker.md` 存在；`AGENTS.md` 第 9 节把"Docker 放开监听/Host 白名单"登记为**长期例外**，说明它不是临时实验 |
| npm 5 平台包（CLI/WebUI） | **是**，与桌面安装包并行的渠道 | `docs/DEVELOPMENT.md`「npm 版（webui）发布」5 个平台 + GitHub Packages 镜像 |
| companion 悬浮窗（runtime + 插件 + UI） | **是**，打包为 `externalBin` 随桌面安装包发出 | `src-tauri/tauri.conf.json` 的 `bundle.externalBin: ["binaries/companion-runtime"]` |

结论：三者**都属于交付范围**，但**都不属于"每轮 QA 都要本机构建"的范围**——它们要么需要对应平台 runner
（npm 平台包 / 安装包），要么需要 Docker 守护进程与镜像拉取（Docker）。本轮按要求只评估，不构建。

## G.1 Docker：缺什么

实测：`docker version` 有 Client 29.7.2（windows/amd64），`docker info` 报
`failed to connect to the docker API at npipe:////./pipe/docker_engine` → **守护进程没运行**。

`Dockerfile` 是三段式（`node:22-bookworm-slim` → Rust 构建 → 运行期 slim），因此要构建还需要：

1. Docker Desktop / dockerd 起来（当前唯一硬阻塞）；
2. 拉 `node:22-bookworm-slim` + 一个 Rust 镜像（数十至数百 MB，取决于基础镜像）；
3. 镜像内 `apt-get` 装构建期依赖（C 工具链、sqlite 头等）；
4. 首次构建要编整个 workspace 的 release 二进制（分钟级）。

**要多久能补**：起 Docker Desktop ≈ 2 分钟；拉镜像 + 首次构建 ≈ 10–20 分钟（取决于网速）。本轮成本远超收益，
未做。**仍未验证**：镜像能否构建成功、容器内 `workbuddy-shift serve --no-open` 能否启动、数据卷挂载与
UID/GID 行为、`WB_SHIFT_LISTEN`/`WB_SHIFT_ALLOWED_HOSTS` 的实际生效路径。

## G.2 npm 5 平台包：缺什么

- 结构：`npm/package.json` 的 `optionalDependencies` 声明 5 个 `workbuddy-shift-<platform>-<arch>@0.7.4`；
  `npm/platform/<tag>/package.json` 用 `os`/`cpu` 限定，`files: ["bin"]`；`npm/scripts/install.js` 按
  `${process.platform}-${process.arch}` 查表复制二进制（`WB_SHIFT_BINARY` 可覆盖成本地路径，离线安装用）。
- 缺的是**二进制本身**：每个平台包里的 `bin/workbuddy-shift*` 必须在**该平台的 runner 上原生编译**
  （`cargo build -p wb-shift-server`）。本机只能产出 `win32-x64` 一份；`darwin-arm64`/`darwin-x64`/
  `linux-x64`/`linux-arm64` 在本机连 `cargo check` 都做不到（见 D 节）。
- 另外 `linux-arm64` 只发 CLI/WebUI，不产出桌面安装包（发布矩阵已写明）。
- **要多久能补**：win32-x64 本机 ≈ 3–5 分钟（release 编译 server）；其余 4 个必须借 CI（`build.yml`
  已有对应 job），本机补不了。**本地可做的验证**：`WB_SHIFT_BINARY=<本地 server 二进制> npm/scripts/install.js`
  能把包装起来并跑 `--version`（未做，属发布链验证，不在本轮）。

## G.3 companion 悬浮窗：缺什么

本轮**已经把构建链跑通了一半**——`pnpm run build:desktop` 成功产出：

```
src-tauri/binaries/companion-runtime-x86_64-pc-windows-gnu.exe   8,855,566 bytes
dist/…（前端 dist，rust-embed 用）
```

也就是说 `externalBin` 的前置条件在本机满足（`docs/DEVELOPMENT.md` 说的"先跑一次 `pnpm run build`"已做到）。
`src-tauri/binaries/` 与 `dist/` 都不进 git（`.gitignore` 覆盖）。

**仍缺**：悬浮窗"运行时"验证需要真实桌面会话 + 已安装的桌面构建（窗口 label / capability /
`plugin:companion|` 前缀都只在真窗口里生效），而
1. 本机 `cargo test -p workbuddy-shift-desktop` 在 Windows GNU 上会 `STATUS_ENTRYPOINT_NOT_FOUND`
   （comctl32 v6 清单问题，`AGENTS.md` 第 11 节已登记）；
2. 跑桌面应用要 GUI 会话，属端到端验证，已由另一路（真实服务端 + 合成数据的端到端）负责，不在本轮。

**要多久能补**：要一台能弹窗的桌面环境 + 已构建的安装包；本轮的 `tauri build --no-bundle` 结果见 E 节。
