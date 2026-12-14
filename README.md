# Quota Deck

![Quota Deck 桌面挂件：雪山湖景上显示 Codex 和 GLM 的额度卡片](assets/readme-banner.webp)

[![最新版本](https://img.shields.io/github/v/release/Moyf/quota-deck)](https://github.com/Moyf/quota-deck/releases/latest)
[![桌面打包](https://github.com/Moyf/quota-deck/actions/workflows/quota-deck-tauri-reference.yml/badge.svg?branch=main)](https://github.com/Moyf/quota-deck/actions/workflows/quota-deck-tauri-reference.yml)
[![MIT 许可证](https://img.shields.io/github/license/Moyf/quota-deck)](LICENSE)

透明置顶桌面挂件，显示 **OpenAI Codex** 的额度、重置倒计时和用量进度。也支持配置额外供应商，详见[添加自定义供应商](#添加自定义供应商)。当前界面为简体中文。

## 安装

从 [GitHub Releases](https://github.com/Moyf/quota-deck/releases) 下载对应安装包：

- Windows x64：运行 `Quota-Deck-*-windows-x64-setup.exe`（Tauri + WebView2）。安装包未签名。
- macOS：Apple Silicon 选 `macos-arm64.dmg`，Intel 选 `macos-x64.dmg`。将 Quota Deck 拖入「应用程序」。两款均为 Tauri + WKWebView，只有临时签名、未公证。
- 从 Electron 切换前先从托盘或菜单栏退出旧版。旧版的历史和设置文件不会被新版本删除，也不会自动导入。需要回退，可下载 [v0.4.0](https://github.com/Moyf/quota-deck/releases/tag/v0.4.0)。

开发构建可从 [Actions](https://github.com/Moyf/quota-deck/actions/workflows/quota-deck-tauri-reference.yml) 对应运行的 Artifacts 下载。

本 fork 还维护可选的 [Windows GPUI 客户端](gpui-desktop/README.md)，与 Tauri 共用采集和计算库，独立构建。

## 快速开始

1. 安装 [Codex CLI](https://developers.openai.com/codex/cli/)，运行 `codex login` 并使用 ChatGPT 账号登录（不是 API Key），再打开 Quota Deck。应用读取本机 `~/.codex/auth.json`，不会刷新或修改登录文件；如果登录仅保存在系统凭据库中，当前版本无法读取。
2. 如需同时显示 **GLM Coding Plan**，在「设置 → 供应商 → GLM Coding Plan → 配置 API」保存 Key。再从挂件右键菜单的「显示供应商」开启 GLM 卡片；如已设置环境变量 `GLM_API_KEY`，则优先使用其值。
3. 点击右下角齿轮、右键小组件或按 `Shift+F10` 打开设置。在「通用」中调整主题、字号、卡片不透明度和刷新间隔。托盘右键菜单仍可用。

## 支持的功能

- **额度一眼看清**：在「设置 → 通用 → 外观 → 额度进度条」切换主窗口和贴边条的显示方式。用量模式从时间轴起点填充已用比例，余量模式从终点反向填充剩余比例。百分比同步切换，日期和当前时间标记保持不变。Codex 还显示重置券和到期提示。
- **查看用量趋势**：Codex 周额度默认按天分隔，在「图表 → 图表显示」中可选「显示上周用量」。余额趋势图和消耗速率图可独立开关；速率图可叠加每日消耗量或预测线。
- **调整预测**：在「图表 → 图表显示」中开启相应图表后，选择余额预测线或消耗预测模式。消耗预测的「均摊」按剩余时间平均分配额度，「高级」按历史同时段消耗分配，没有有效消耗记录时回退到均摊。可在「图表 → 计算参数」中实时调整并重置参数。
- **贴边自动隐藏**：在「设置 → 通用 → 窗口」中开启，通过滑块调整贴边条长度（80–400 px），也可输入更大的整数，实际长度不超过屏幕可用范围。解锁后把小组件拖到任一屏幕边缘并松手，迷你条优先显示 Codex 本周额度。分隔线对应本地零点，白线标出当前时间。竖条由下向上读，横条由左向右读。悬停或点击展开，移开后收起。拖离边缘或关闭开关即可取消停靠。
- **桌面置顶**：卡片可拖动排序、折叠或隐藏；支持浅色、深色和跟随系统。

## 添加自定义供应商

支持通过一次 **HTTPS GET** 返回 JSON、并使用固定认证请求头的额度接口，无需编写代码。

1. 选择「设置 → 供应商 → 打开配置文件」。在 `extra-providers.json` 的 `providers` 数组里加入下面的对象。
2. 换成供应商的正式接口，按实际响应调整字段路径和单位；保存配置后点「立即刷新」。
3. 在「供应商」页找到新增的来源，选择「配置 API」，或通过 `auth.env` 指定的环境变量提供 Key。**不要把 Key 写进 JSON。**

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

更多字段说明、图表设置及离线校验命令见[自定义供应商配置指南](examples/README.md)。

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

[Tauri 客户端](tauri-desktop/README.md)使用 Windows WebView2 或 macOS WKWebView 显示界面，由 Rust 采集额度并计算图表。启动即连接。默认使用独立数据目录，不会自动导入 Electron 历史或供应商密钥。已安装过 Tauri 测试版的用户升级时会沿用同一个数据目录。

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
