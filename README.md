<div align="center">
  <img src="public/icon-transparent.png" width="104" alt="WorkBuddy Shift" />

  <h1>WorkBuddy Shift</h1>

  <p><strong>多个 WorkBuddy / CodeBuddy 账号，一套界面管完。</strong></p>
  <p>一键切换 WorkBuddy、CodeBuddy IDE、CodeBuddy CLI、VS Code 与 JetBrains 插件账号；<br />
  把会话带到另一个账号并持续同步；积分到期、请求用量与 Token 消耗一眼看清。</p>

  <p>
    <a href="https://github.com/magicapple123/workbuddy-shift/releases/latest"><img src="https://img.shields.io/github/v/release/magicapple123/workbuddy-shift?label=release" alt="release" /></a>
    <a href="https://github.com/magicapple123/workbuddy-shift/actions/workflows/test.yml"><img src="https://img.shields.io/github/actions/workflow/status/magicapple123/workbuddy-shift/test.yml?branch=main&amp;label=CI" alt="CI" /></a>
    <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-6e7781" alt="platform" />
    <a href="./LICENSE"><img src="https://img.shields.io/github/license/magicapple123/workbuddy-shift?color=3fb950" alt="license" /></a>
  </p>

  <p>
    <a href="https://github.com/magicapple123/workbuddy-shift/releases/latest"><strong>下载安装</strong></a>
    &nbsp;·&nbsp;
    <a href="https://magicapple123.github.io/workbuddy-shift/"><strong>在线演示</strong></a>
    &nbsp;·&nbsp;
    <a href="docs/FAQ.md">常见问题</a>
  </p>

  <sub>在线演示为只读模式，数据全部虚构，业务操作已禁用</sub>
</div>

![账号管理：所有账号的登录状态、积分余额与到期资源集中在一页](docs/images/accounts-overview.png)

<sub>文中截图均取自内置演示模式，账号、积分与会话全部是虚构数据。</sub>

> **非官方第三方工具**，与腾讯 / WorkBuddy / CodeBuddy 无任何关联。本项目基于 workbuddy-switch（MIT）二次开发，是独立产品线，**不兼容原项目的用户数据与更新通道**。

## 它解决什么问题

| 你遇到的 | 它会做的 |
| --- | --- |
| 一台机器上好几个账号，来回退出、重新登录 | 账号集中管理，五类客户端一键切换，切完自动把客户端拉起来 |
| 换了账号，之前的会话在新账号里看不到 | 把会话复制或迁移到目标账号，之后还能持续同步 |
| 不知道哪个账号积分快过期、这个月到底花了多少 | 积分到期倒计时 + 官方请求用量 + Token 统计，可导出 CSV / Excel |
| 磁盘被会话、备份和回收站一点点吃满 | 四类占用一眼看清，清理先进回收站，随时可恢复 |

## 核心功能

### 1. 账号：一个界面，管住所有客户端

- **添加**：OAuth 扫码登录，或用备份文件导入 / 导出整个账号库；账号可以加备注，卡片上显示账号名 / 手机号 / 备注由你决定。
- **一眼看清**：卡片上直接有登录状态、积分余额、最近到期的积分包与「即将限额」标记；临期积分会高亮，还能按紧迫程度排序。
- **一键切换**：每张卡片都能把账号切到 WorkBuddy（国内 / 国际）、CodeBuddy IDE（国内 / 国际）、CodeBuddy CLI、VS Code 插件与 JetBrains 插件；桌面客户端会自动关闭并用新账号重启，切完就能继续用。
- **客户端入口**：页头的客户端图标可以聚焦已运行的窗口，或拉起没开的那个；用不到的客户端入口能在设置里关掉。

### 2. 会话：换账号，会话跟着走

把当前账号的会话带到另一个账号，有两种方式：

- **复制**：生成新 id 的副本，源账号原样保留，云端归属目标账号——WorkBuddy、VS Code 插件与「关联会话」页用的是这种方式。
- **迁移**：直接改会话归属，源账号不再显示——CodeBuddy IDE 的切号弹窗用的是这种方式，弹窗里会写明是迁移还是复制。

复制过的会话会自动建立**关联**：同一会话在各账号里的副本归成一组，按客户端集中查看。

- **同步**：只把来源账号的新增内容增量同步过去，也可以一次把多个待同步组安全快进——有分歧的组自动跳过并说明原因。
- **分歧**：真的出现内容分歧时，打开「会话关联图」选择保留哪一份，统一到其他账号。
- **清理**：关联组支持批量删除；会话已被删除的失效组可以一键清理关联关系，不动账号里的内容。

「新增关联会话」可以从会话树里勾选要复制的会话，顺带把来源账号的工作记忆（`MEMORY.md`）追加到目标账号——只补目标里没有的行，不覆盖已有内容。

会话正文有坏行时，不再整个会话都读不出来：会指出是哪个文件、第几行、多少字节，可以复制诊断；确认后跳过坏行继续复制，并在回执里逐行记账。

![关联会话：同一会话在 5 个账号中的副本，共同旧版与两条独立更新分支](docs/images/session-links-branches.png)

### 3. 用量：积分什么时候到期，Token 花在哪

- **积分到期**：自动查询每个账号的剩余积分与到期时间，7 天内到期高亮并标注「建议优先使用」。
- **积分统计**：汇总官方请求用量——总览、近 30 天趋势、账号消耗构成、按模型分类、请求明细与资源包明细（获取 / 到期精确到秒，24 小时内到期标红）。
- **Token 统计**：按来源（WorkBuddy 国内版 / 国际版、CodeBuddy IDE、CLI、VS Code、JetBrains）查看总量与趋势、构成占比、活跃热力图、项目与模型 Top 10、会话排行。默认保留已删除会话的历史用量，可在设置里关闭并清空。
- **导出与缓存**：两页都能导出 CSV 与 Excel；统计数据在后台预热并缓存在进程内，再次打开不必重新全量扫描，也可以随时手动刷新。

![积分统计：官方请求用量、每日趋势与账号消耗构成](docs/images/credit-statistics.png)

![Token 统计：按来源汇总的 Token 总览、趋势与构成](docs/images/token-statistics.png)

### 4. 自动化：签到、旅行、轮换、限额

- **自动签到与保活**：在设定时间段内为允许的账号核验签到并补签。保活检查到期时间和闲置时长，默认闲置 12 小时后进入续期。逾期时账号卡片和桌面托盘会提示，桌面每账号 24 小时最多发一条系统通知。账号页「全部续期」可手动检查两种档位的账号。
- **派猫猫旅行**：按官方状态自动派发或领取奖励，开关即时生效（仅国内版）。
- **CodeBuddy CLI 自动轮换**：后台把积分最紧迫的账号设为 CLI 默认账号；检测到有 CLI 会话在运行时会跳过本次切换并提示。
- **限额监听**：合并本机日志与客户端 hook 信号，显示「哪个账号的哪个模型被限流、官方给出的恢复时刻」；hook 可一键接入 / 卸载，IDE 与 VS Code 插件走本地日志扫描。

### 5. 磁盘与桌面：清理、悬浮窗、外观

**存储管理**把工具数据、客户端数据、会话资产包与回收站四类体积拆开算清，可以按分类或单个会话清理：先预览要删的内容再确认，删除先进回收站、可恢复，也能一键在文件夹中显示。客户端正在运行时，会话类清理会被锁定，不会删到正在写入的文件。

**会话悬浮窗**是桌面版自带的常驻悬浮栏，把 Codex、WorkBuddy、CodeBuddy IDE 与 VS Code 插件的任务状态集中到桌面：运行中、待确认、已完成一眼可见，悬停看信息卡，点击回到对应的窗口或会话。详见[会话悬浮窗文档](docs/companion.md)。

外观支持浅色 / 深色 / 跟随系统，积分条可选主题蓝或绿橙红状态色，也可以隐藏不用的「关联会话」菜单。

<table>
  <tr>
    <td width="50%"><img src="docs/images/settings.png" alt="设置页：按节收纳，支持搜索与深链" /></td>
    <td width="50%"><img src="docs/images/accounts-dark.png" alt="深色模式下的账号管理" /></td>
  </tr>
  <tr>
    <td align="center"><sub>设置：按节收纳，可搜索、可深链</sub></td>
    <td align="center"><sub>深色模式</sub></td>
  </tr>
</table>

## 更多能力

| 能力 | 说明 |
| --- | --- |
| 设置跨账号同步 | 切换 WorkBuddy 账号并重启客户端时，把主题、外观资源、权限模式、提示音与语言同步到目标账号；覆盖前自动备份，备份失败则不写入 |
| 定时任务搬运 | 切号时把能搬运的 WorkBuddy 定时任务复制到目标账号，原任务改为暂停；含技能、连接器或项目空间引用的任务只提示、不复制 |
| 设置包 | 把签到、旅行、轮换、限额四份配置导出成一个 JSON 跨机搬运；导入前自动备份，任一字段不合法则整体拒绝 |
| 诊断与修复 | 一键预览 / 导出诊断包；「未完成的写入」可查看与结束；同步记录损坏时可自助修复 |
| 通知与日志 | 应用内提示存档最近 100 条；前端错误落盘，可在设置中打开日志目录 |
| 开机自启 | 桌面版可设为登录时静默启动到托盘；开启保活时建议开启 |
| 自动更新 | 从 GitHub Releases 检查新版本，整包更新经签名校验；侧栏版本号点一下就能检查 |
| 权限检测 | macOS「App 管理 / 完全磁盘访问」授权的引导与检测 |

## 支持的工具

| 工具 | 账号切换 | 会话复制 | 自动关闭重开 | 自动轮换 | 悬浮窗监听 |
| --- | :---: | :---: | :---: | :---: | :---: |
| WorkBuddy 国内版 | ✓ | ✓ | ✓ | — | ✓ |
| WorkBuddy 国际版 | ✓ | ✓ | ✓ | — | ✓ |
| CodeBuddy IDE（国内版 / 国际版） | ✓ | ✓ | ✓ | — | ✓ |
| CodeBuddy CLI | ✓ | — | — | ✓ | — |
| VS Code CodeBuddy 插件 | ✓ | ✓ | ✓ | — | ✓ |
| JetBrains IDE 插件（IDE 全家桶 / Android Studio） | ✓ | ✓ ¹ | ✓ | — | — |

✓ 表示支持，— 表示不支持。

- 设置 →「支持工具」可以按客户端逐个开关入口（WorkBuddy 国内版与国际版是两个独立开关）；关掉后该端入口、状态轮询与相关数据视图一并隐藏，不影响账号库与其它端。
- ¹ JetBrains 的会话复制入口在「关联会话 → 新增关联会话」，不在切号弹窗。
- CodeBuddy CLI 切换时会先关闭正在运行的 CLI，当前会话会中断且不会自动重开；其余各端可以在客户端运行时自动完成切换。
- CodeBuddy IDE 首次使用前需要手动打开并登录一次。

## 安装

前往 [Releases](https://github.com/magicapple123/workbuddy-shift/releases/latest) 下载对应平台的安装包：

| 平台 | 安装包 | 安装方式 |
| --- | --- | --- |
| macOS Apple Silicon（M 系列） | `workbuddy-shift_<版本>_aarch64.dmg` | 打开 DMG，把 `WorkBuddy Shift.app` 拖进「应用程序」 |
| macOS Intel | `workbuddy-shift_<版本>_x86_64.dmg` | 同上 |
| Windows x64 | `workbuddy-shift_<版本>_x64-setup.exe` | 运行安装程序，按提示完成 |
| Linux x64 | `workbuddy-shift-linux-x86_64.deb` / `workbuddy-shift-linux-x86_64.AppImage` | Debian / Ubuntu 装 `.deb`；其他发行版给 AppImage 加执行权限后直接运行 |

<details>
<summary><strong>macOS 首次打开被拦下 / 切换账号提示无权限</strong></summary>

首次启动若提示「无法验证开发者」，在 Finder 中按住 Control 点击应用并选择「打开」，或到「系统设置 → 隐私与安全性」选择「仍要打开」。

仅当安装包来自上面的官方 Releases、系统仍提示「已损坏」时，再执行：

```bash
xattr -rd com.apple.quarantine "/Applications/WorkBuddy Shift.app"
```

切换账号需要写入 WorkBuddy 的认证文件，macOS 要求授权「App 管理」（或「完全磁盘访问」）：

1. 首次切换报「无权限」时，点「打开系统设置」；
2. 优先在 **App 管理** 里打开 WorkBuddy Shift 的开关；没有这一项，就去 **完全磁盘访问** 把 WorkBuddy Shift 拖进带箭头的框；
3. 授权后重启本应用生效；设置页的「权限检测」可以随时验证。

</details>

### 第一次使用

1. 打开应用 → 点「OAuth 扫码添加」登录账号（或「导入备份」导入已有的账号备份）。
2. 在账号卡片上点切换图标，选择要切到哪个客户端；运行中的客户端会自动关闭并重启。
3. 需要把当前会话带过去，就在弹窗里勾上「复制会话 / 迁移会话」再切换。
4. 侧栏的「关联会话」「积分统计」「Token 统计」「存储管理」可以查看副本状态、用量明细与磁盘占用。

## 其它形态

### npm / WebUI

在浏览器里用，界面与桌面版一致：

```bash
npm i -g workbuddy-shift
workbuddy-shift          # 启动本地服务并自动打开浏览器
workbuddy-shift status   # 在终端查看当前账号
```

WebUI 不提供会话悬浮窗、开机自启与自动更新（桌面版专属）；自动签到、派猫猫旅行、自动轮换与后台保活由服务端后台执行，关掉网页后只要服务进程仍运行就会继续。后台保活启动后立即执行，之后每小时执行；同机桌面端与 WebUI server 共用文件锁，避免重复续期。支持 macOS（Apple Silicon / Intel）、Windows x64、Linux x64 与 Linux ARM64。npm 镜像同步可能延迟，安装不到最新版时可加 `--registry=https://registry.npmjs.org`。

<details>
<summary>npmjs 不可用时的备用渠道</summary>

GitHub Packages 上有同号内容（仓库 →「Packages」）：

```bash
npm login --registry=https://npm.pkg.github.com   # 需要 GitHub token，至少 read:packages
npm i -g @magicapple123/workbuddy-shift --registry=https://npm.pkg.github.com
```

`npm login` 只写入 token，不建立 scope 映射，所以安装时要带 `--registry`。长期使用可以执行
`npm config set @magicapple123:registry https://npm.pkg.github.com`，之后不必每次带。

</details>

### Docker

适合 NAS / 家庭服务器长期在线：

```bash
docker run -d --name workbuddy-shift --restart unless-stopped \
  -p 127.0.0.1:57910:57910 -v "$PWD/data:/data" \
  -e TZ=Asia/Shanghai ghcr.io/magicapple123/workbuddy-shift:latest
```

仓库根目录也带 `docker-compose.yml`，`docker compose up -d` 即可。默认只监听宿主机 `127.0.0.1`；容器看不到宿主机进程，客户端相关功能需要额外挂载客户端目录。详见 [Docker 部署](docs/docker.md)。

## 数据与安全

- **只在本机读写**：账号库、统计与会话都在你自己的磁盘上；应用不提供云端账号，也不上传任何数据。
- **写前先备份**：复制、同步、设置同步都会把目标位置的原件备份到唯一目录；备份失败就中止，目标一个字节都不改。
- **删除可恢复**：清理先进回收站，恢复时若目标位置已有同名内容会拒绝覆盖。
- **凭据默认只读解密**：需要写入时才开启「写操作解密」。
- **更新包签名校验**：自动更新只接受通过签名校验的整包。

发现安全问题请按 [SECURITY.md](SECURITY.md) 私下报告，不要开公开 Issue。

## 常见问题

- 令牌能保活多久？为什么反复弹钥匙串？
- 限额标记是从哪来的？
- 复制之后「共消耗」为什么不是两边相加？
- 为什么切号弹窗里 JetBrains 没有「复制会话」？
- 为什么 A 账号的历史 Token 算到了 B 账号？
- 能不能手动复制 jsonl 当副本？账号会不会被风控？

以上问题都在 [docs/FAQ.md](docs/FAQ.md) 里有详细说明；遇到报错可以先用「设置 → 诊断与修复」导出诊断包，再带上它提 issue。

## 开发

<details>
<summary>本地开发、测试与构建</summary>

```bash
corepack enable pnpm      # 或 npm i -g pnpm；版本由 package.json 的 packageManager 固定
pnpm install              # 根目录一次装完根工程与 companion-ui
pnpm run tauri dev        # 前端（Vite）+ 桌面壳；首次会构建内置悬浮窗资源

pnpm run typecheck        # tsc strict
pnpm run lint             # ESLint，warnings 上限 9（棘轮，新增即失败）
pnpm test                 # 前端单元测试（vitest）
pnpm run build            # 生产构建
```

贡献流程、提交前检查与 PR 要求见 [CONTRIBUTING.md](CONTRIBUTING.md)；Rust 侧检查与仓库级契约检查见 [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md)。工程约定与 AI / 人工协作入口见 [AGENTS.md](AGENTS.md)，分层与目录职责见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。

</details>

## 许可

[MIT](./LICENSE)。基于 workbuddy-switch（MIT）二次开发，上游版权声明见 [NOTICE](./NOTICE)。

版本更新记录见 [Releases](https://github.com/magicapple123/workbuddy-shift/releases)。
