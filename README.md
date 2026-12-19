# Quota Deck

![Quota Deck 桌面挂件：雪山湖景上显示 Codex 和 GLM 的额度卡片](assets/readme-banner.webp)

[![最新版本](https://img.shields.io/github/v/release/Moyf/quota-deck)](https://github.com/Moyf/quota-deck/releases/latest)
[![桌面打包](https://github.com/Moyf/quota-deck/actions/workflows/quota-deck-tauri-reference.yml/badge.svg?branch=main)](https://github.com/Moyf/quota-deck/actions/workflows/quota-deck-tauri-reference.yml)
[![MIT 许可证](https://img.shields.io/github/license/Moyf/quota-deck)](LICENSE)

透明置顶桌面挂件，显示 **OpenAI Codex** 的额度、重置倒计时和用量进度。也支持配置额外供应商，详见[添加自定义供应商](#添加自定义供应商)。当前界面为简体中文。

## 安装

从 [GitHub Releases](https://github.com/Moyf/quota-deck/releases) 下载对应安装包：

- Windows x64：运行 `Quota-Deck-*-windows-x64-setup.exe`（Tauri + WebView2）。安装包未签名。
  安装界面跟随 Windows 显示语言，支持英语、简体中文、繁体中文和日语；没有匹配的语言时使用英语。
- macOS：Apple Silicon 选 `macos-arm64.dmg`，Intel 选 `macos-x64.dmg`。将 Quota Deck 拖入「应用程序」。两款均为 Tauri + WKWebView，只有临时签名、未公证。
- 从 Electron 切换前，请先从托盘或菜单栏退出旧版，避免重复查询。Tauri 沿用本机 Codex 登录，独立保存历史和设置。首次使用时从本次采样开始画图，旧版数据原样保留。详见[数据目录与升级](docs/data-and-privacy.md#数据目录与升级)。需要回退时可下载 [v0.4.0](https://github.com/Moyf/quota-deck/releases/tag/v0.4.0)。

开发构建可从 [Actions](https://github.com/Moyf/quota-deck/actions/workflows/quota-deck-tauri-reference.yml) 对应运行的 Artifacts 下载。

## 快速开始

1. 安装 [Codex CLI](https://developers.openai.com/codex/cli/)，运行 `codex login` 并使用 ChatGPT 账号登录（不是 API Key），再打开 Quota Deck。应用读取本机 `~/.codex/auth.json`，不会刷新或修改登录文件；如果登录仅保存在系统凭据库中，当前版本无法读取。
2. 如需同时显示 **GLM Coding Plan**，在「设置 → 供应商 → GLM Coding Plan → 配置 API」保存 Key。再从挂件右键菜单的「显示供应商」开启 GLM 卡片；如已设置环境变量 `GLM_API_KEY`，则优先使用其值。
3. 点击右下角齿轮、右键小组件或按 `Shift+F10` 打开设置。在「通用」中调整主题、字号、卡片不透明度和刷新间隔。托盘右键菜单仍可用。

### 提前重置

右键挂件 → Codex →「添加提前重置」。按公告填写日期和时间，默认明天本地 08:00。选择地区时按目标日期处理夏令时，选固定 UTC 偏移时不随夏令时变化。检查本地时间预览后保存。若时间重复，请选择对应时刻。

仅支持当前账号本周额度自然重置前的未来时间。黄色时间和橘黄菱形仅供估算。启用「展示用量建议」时，有效的提前重置时间可作为建议截止，不会改动实际额度、自然周期、重置券或预测。券前视图只显示范围内的标记。可在同一菜单修改或移除，到期自动恢复。未获得账号分组或有效周额度时不可添加。

### 从命令行退出（Windows Tauri）

在 PowerShell 中运行以下命令，等待当前 Windows 会话中的挂件保存窗口布局并正常退出。以下示例读取安装程序登记的实际目录，适用于全新安装、自定义路径和升级后沿用旧目录的情况。

```powershell
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Quota Deck'
$dir = (Get-ItemPropertyValue -LiteralPath $key -Name InstallLocation -ErrorAction Stop).Trim('"')
$exe = Join-Path $dir 'quota-deck-tauri.exe'
$quit = Start-Process -FilePath $exe -ArgumentList '--quit' -Wait -PassThru
if ($quit.ExitCode -ne 0) { throw 'Quota Deck 未确认退出' }
```

单独传入 `--quit`。未运行时返回 0，不打开窗口。等待超过 10 秒或无法发送请求时返回 1，不强制结束进程。与其他参数混用时返回 2。首次升级前若旧版本仍在运行，请先从托盘退出旧版。

### 单独设置供应商网络

打开「设置 → 供应商」，在需要调整的供应商下选择「网络设置」。例如，给 Codex 选「手动代理」，填入本机 Clash 的 HTTP 或 Mixed 端口（如 `http://127.0.0.1:7897`，请换成实际端口），给 GLM 选「直连」，其他供应商不变。

- **Codex**：沿用已有设置。默认「自动」读取代理环境变量（`HTTPS_PROXY`、`ALL_PROXY`、`NO_PROXY`）和 Windows / macOS 静态代理，不支持 PAC 脚本。
- **GLM**：「自动」保留原有行为，仅读取代理环境变量；也可直连或手动指定本机 HTTP 代理。
- **自定义供应商**：默认直连，可单独指定本机 HTTP 代理。先核对地址并授权，再测试。若解析结果含私网地址，只能直连。

先点「测试连接」，确认后点「保存」。测试只查询当前供应商，不写入历史，也不保存草稿。手动代理连接失败时不会自动改走直连。若 Codex 网络已通但提示登录，请用 `codex login` 登录 ChatGPT。

## 支持的功能

- **额度一眼看清**。在「设置 → 通用 → 外观 → 额度进度条」切换用量或余量。主窗口和标准贴边条在用量模式下从起点填充已用比例，在余量模式下从终点反向填充剩余比例。Codex 还显示重置券和到期提示。
- **查看用量趋势**：Codex 周额度默认按天分隔。点击「本周」两侧箭头，按 7×24 小时查看本地历史或回到本周。历史范围取决于近 8 周的记录。从本周向右可预览下周，白色菱形标出已知的重置券到期时间，悬停查看具体时刻。翻页不请求接口。余额趋势图和消耗速率图可独立开关；速率图可叠加每日消耗量或预测线。
- **调整预测**。在「图表 → 图表显示」中独立控制余额预测线和消耗预测线。金线可关闭，也可选「均分预测」按每天的用量峰段分配、「高级预测」按历史同时段分配，或「自适应预测」根据实耗和作息估计未来用量。自适应下「展示用量建议」默认开启：预计到期前用不完、且剩余不足半个周期时，金线从近期预测平滑过渡到临期分配；关闭后按预测画同一条线。建议采用自然重置、已启用的重置券期限或有效的一次性提前重置中最早的截止，不改变预测、实测消耗或余额预测。详见[四档消耗指导](rust-forecast/README.md#四档消耗指导)。
- **贴边自动隐藏**。默认开启，可在「设置 → 通用 → 窗口」中关闭。解锁后把挂件拖到屏幕边缘松手。悬停或点击展开，移开后收起。拖离边缘或关闭开关即可取消停靠。迷你条优先显示 Codex 本周额度，可调整长度、消耗方向和主题。
- **红警电量管**。在「贴边条主题」中选用。绿灯表示剩余，红灯表示已用，白色指针表示时间进度。切换用量或余量只改变读数。有可用的 Codex 重置券且到期时间已知时，电量管显示最近一张券的倒计时，最后 24 小时精确到秒。
- **桌面置顶**：卡片可拖动排序、折叠或隐藏；支持浅色、深色和跟随系统。

## 添加自定义供应商

自定义供应商通过 GET 请求读取 JSON，使用固定认证请求头。默认要求 HTTPS 域名。Tauri 版也可显式启用[本机 HTTP 接口](#本机-http-接口)。

1. 在「设置 → 供应商」中选择「新增供应商」，填写名称、HTTPS 接口、认证方式和用量字段，按需添加周额度或月额度。选择「保存并核对」。
2. 点击「核对地址」，确认接口、认证请求头和解析地址都符合预期，再输入 API Key，选择「保存并授权」。**不要把 Key 写进 JSON。**
3. 在采集端选择「测试连接」。后续可在该来源的「配置 API 与管理」中修改配置或撤销授权。

需要高级映射时，选择「打开配置文件」，在 `extra-providers.json` 的 `providers` 数组里加入来源，保存后刷新，再按上述步骤核对并授权。

例如接口返回 `{"usage":{"usedPercent":38,"resetInSeconds":7200}}`，可用以下配置。域名和数据均为示例，不要向示例域名发送凭据：

```json
{
  "id": "demo-quota",
  "name": "示例额度",
  "auth": { "env": "DEMO_QUOTA_API_KEY", "header": "X-API-Key" },
  "request": { "url": "https://quota.example.com/v1/usage" },
  "slots": [
    {
      "id": "primary",
      "label": "5h 窗口",
      "used": { "path": ["usage", "usedPercent"], "unit": "percent" },
      "reset": { "path": ["usage", "resetInSeconds"], "unit": "in-seconds" },
      "period": { "value": 5, "unit": "hours" }
    }
  ]
}
```

更多 JSON 字段示例见[旧版配置指南](examples/README.md)。Tauri 的授权和存储方式见[客户端说明](tauri-desktop/README.md#数据与授权)。

### 本机 HTTP 接口

在 Tauri 版「设置 → 供应商 → 新增供应商」中勾选「本机 HTTP 接口（仅回环直连）」。地址必须使用 `http://127.0.0.1:端口/路径` 或 `http://localhost:端口/路径`，端口范围为 1–65535。请使用服务专属的随机 Key，核对进程和端口后再授权。切勿使用外部服务的凭据。

例如本机服务通过 `X-API-Key` 认证，返回 `{"usage":{"used":25,"total":100}}`。填写已用字段 `usage.used`、总量字段 `usage.total`。高级配置可将以下对象加入 Tauri 数据目录下 `extra-providers.json` 的 `providers` 数组。

```json
{
  "id": "local-example",
  "name": "本机示例",
  "request": {"url": "http://127.0.0.1:18080/usage", "allowLocal": true},
  "auth": {"env": "LOCAL_EXAMPLE_KEY", "header": "X-API-Key"},
  "slots": [{
    "id": "primary", "label": "用量",
    "used": {"path": ["usage", "used"], "unit": "count"},
    "limit": {"path": ["usage", "total"], "unit": "count"}
  }]
}
```

本机接口可选返回顶层 `sampledAtMs`（Unix 毫秒，须为正整数且不晚于本机时间）。读取缓存时沿用真实采集时间，重复时间戳不会增加图表样本。相对重置时间以采集时刻为准。采集失败且有上次快照时，须同时返回原采集时间和 `"stale": true`，挂件会标记旧数据。手动刷新会发送 `Cache-Control: no-cache`，具体更新频率由本机服务控制。

## 数据与隐私

详见[数据与隐私说明](docs/data-and-privacy.md)。

## 闪退排查

窗口不见时，先检查 Windows 系统托盘或 macOS 菜单栏是否仍有 Quota Deck 图标。若应用已退出，请查 Windows「可靠性监视器」（`perfmon /rel`）或 macOS「控制台 → 崩溃报告」。v0.4.0 Electron 版的 `runtime.jsonl` 诊断日志不适用于 Tauri 版。

## 开发

正式版的开发与打包见 [Tauri 构建说明](tauri-desktop/README.md#运行)。以下是维护旧 Electron 客户端的命令。

[Rust 共享库](rust-core/README.md)可独立测试，包含采集、历史、实测速率和预测。旧 Electron 客户端的构建与运行无需安装 Rust。

需要 Node.js 22.12+ 和 pnpm。在仓库目录运行：

```sh
pnpm install --frozen-lockfile
pnpm desktop:demo
```

演示使用虚构数据，不读取账号认证、不联网。使用真实额度则运行 `pnpm desktop`。

| 命令 | 用途 |
| --- | --- |
| `pnpm test` | 单元测试 |
| `pnpm test:desktop` | 使用隐藏 Electron 窗口和假数据跑回归测试，临时数据跑完自动清理 |
| `pnpm build:desktop` | 构建应用目录 |
| `pnpm pack:desktop` | 构建 Windows 便携版，运行 `dist/desktop/Quota Deck.exe` |
| `pnpm pack:installer` | 在原生 Windows 或 macOS 上构建当前架构的安装包，输出到 `dist/installers/` |

## Tauri 桌面版

[Tauri 客户端](tauri-desktop/README.md)使用 Windows WebView2 或 macOS WKWebView 显示界面，由 Rust 采集额度并计算图表。启动即连接。升级时继续使用同一 Tauri 数据目录内的兼容记录。

## Star History

<a href="https://www.star-history.com/?repos=Moyf%2Fquota-deck&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=Moyf/quota-deck&amp;type=date&amp;theme=dark">
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=Moyf/quota-deck&amp;type=date">
    <img alt="Quota Deck 的 GitHub Star 增长曲线" src="https://api.star-history.com/chart?repos=Moyf/quota-deck&amp;type=date">
  </picture>
</a>

## 贡献者

| 头像 | GitHub ID |
| :---: | --- |
| <img src="https://avatars.githubusercontent.com/u/4013062?v=4&amp;s=88" alt="" width="44" height="44"> | [@Moyf](https://github.com/Moyf) |
| <img src="https://avatars.githubusercontent.com/u/84430289?v=4&amp;s=88" alt="" width="44" height="44"> | [@hanekit](https://github.com/hanekit) |
| <img src="https://avatars.githubusercontent.com/u/322080715?v=4&amp;s=88" alt="" width="44" height="44"> | [@jingkewsword](https://github.com/jingkewsword) |

[MIT License](LICENSE)
