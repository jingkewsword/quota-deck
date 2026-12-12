# Quota Deck

![Quota Deck 桌面挂件：雪山湖景上显示 Codex 和 GLM 的额度卡片](assets/readme-banner.webp)

[![最新版本](https://img.shields.io/github/v/release/Moyf/quota-deck)](https://github.com/Moyf/quota-deck/releases/latest)
[![桌面打包](https://github.com/Moyf/quota-deck/actions/workflows/desktop-packages.yml/badge.svg?branch=main)](https://github.com/Moyf/quota-deck/actions/workflows/desktop-packages.yml)
[![MIT 许可证](https://img.shields.io/github/license/Moyf/quota-deck)](LICENSE)

透明置顶桌面挂件，显示 **OpenAI Codex** 的额度、重置倒计时和用量进度。也支持配置额外供应商，详见[添加自定义供应商](#添加自定义供应商)。当前界面为简体中文。

## 选择客户端

| 客户端 | 平台 | 获取方式 |
| --- | --- | --- |
| Electron（默认） | Windows x64、macOS Apple Silicon 和 Intel | [正式版下载](https://github.com/Moyf/quota-deck/releases)，安装和使用方法见下文 |
| Rust + GPUI（可选预览） | Windows x64 | 按 [GPUI 试用指南](gpui-desktop/README.md) 从源码构建，或下载对应提交的 Actions 产物 `quota-deck-gpui-win-x64` |

两个版本可以分别安装。切换前请从托盘彻底退出当前版本，避免向同一份历史重复采样。GPUI 沿用可归属的本机历史，单独保存窗口偏好。内置 GLM 和自定义供应商的授权方式有差异，试用前请先看[数据与隐私](docs/data-and-privacy.md)。

## 安装

从 [GitHub Releases](https://github.com/Moyf/quota-deck/releases) 下载对应安装包：

- Windows x64：运行 `.exe` 安装程序，然后在开始菜单打开 Quota Deck。安装程序未签名。
- Windows x64 便携版：下载 `Quota-Deck-*-portable.zip`，解压后运行「Quota Deck」文件夹里的 exe，无需安装。
- macOS：Apple Silicon 选 `arm64`，Intel 选 `x64`。打开 `.dmg`，将 Quota Deck 拖入「应用程序」。应用仅使用临时签名（ad hoc），未使用开发者证书或公证；首次启动可能被 Gatekeeper 拦截，确认下载来源后可在「系统设置 → 隐私与安全性」选择「仍要打开」。

开发构建可从 [Actions](https://github.com/Moyf/quota-deck/actions/workflows/desktop-packages.yml) 对应运行的 Artifacts 下载。

## 快速开始

以下操作适用于 Electron。GPUI 的设置入口和回退步骤见[试用指南](gpui-desktop/README.md)。

1. 安装 [Codex CLI](https://developers.openai.com/codex/cli/)，运行 `codex login` 并使用 ChatGPT 账号登录（不是 API Key），再打开 Quota Deck。应用读取本机 `~/.codex/auth.json`，不会刷新或修改登录文件；如果登录仅保存在系统凭据库中，当前版本无法读取。
2. 如需同时显示 **GLM Coding Plan**，在「设置 → 供应商 → GLM Coding Plan → 配置 API」保存 Key。环境变量 `GLM_API_KEY` 优先；Linux 源码运行请使用环境变量。
3. 点击右下角齿轮、右键小组件或按 `Shift+F10` 打开设置。在「通用」中调整主题、字号、卡片不透明度和刷新间隔。托盘右键菜单仍可用。

## 支持的功能

- **额度一眼看清**：显示套餐、使用量、重置倒计时和时间进度。Codex 还显示重置券和到期提示。
- **查看用量趋势**：Codex 周额度默认按天分隔，在「图表 → 图表显示」中可选「显示上周用量」。余额趋势图和消耗速率图可独立开关；速率图可叠加每日消耗量或预测线。
- **调整预测**：在「图表 → 图表显示」中开启相应图表后，选择余额预测线或消耗预测模式。消耗预测的「均摊」按剩余时间平均分配额度，「高级」按历史同时段消耗分配，历史不足时回退到均摊。可在「图表 → 计算参数」中实时调整并重置参数。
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

## 开发

两个客户端可以独立构建。GPUI 复用 [Rust 共享库](rust-core/README.md)，无需其他 Rust 前端。Windows 上可用 `cargo run --locked --manifest-path gpui-desktop/Cargo.toml -- --fixture-test` 打开 GPUI 合成示例，详见[构建要求与模块说明](gpui-desktop/README.md)。

Electron 需要 Node.js 22.12+ 和 pnpm。在仓库目录运行以下命令。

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
