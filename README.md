# Quota Deck

![Quota Deck 桌面挂件：雪山湖景上显示 Codex 和 GLM 的额度卡片](assets/readme-banner.webp)

[![最新版本](https://img.shields.io/github/v/release/Moyf/quota-deck)](https://github.com/Moyf/quota-deck/releases/latest)
[![桌面打包](https://github.com/Moyf/quota-deck/actions/workflows/desktop-packages.yml/badge.svg?branch=main)](https://github.com/Moyf/quota-deck/actions/workflows/desktop-packages.yml)
[![MIT 许可证](https://img.shields.io/github/license/Moyf/quota-deck)](LICENSE)

透明置顶桌面挂件，显示 **OpenAI Codex** 的额度、重置倒计时和用量进度。也支持配置额外供应商，详见[添加自定义供应商](#添加自定义供应商)。当前界面为简体中文。

**Windows 多窗口采集**  支持此协议的 Electron、GPUI 和 Tauri 共用数据目录时，先连接的客户端采集，其他窗口显示「只读跟随」。跟随端每 30 秒或手动刷新时重新检查采集权。主程序退出或崩溃后，最先拿到锁的跟随端接手。卡死的进程仍持锁，请从托盘退出或结束该进程，勿删除锁文件。旧版不参与协调，需先退出。

Codex 历史按当前成员与工作区匹配。GLM 和自定义额度窗口通过本机管道共享显示数值，沿用采集时间，不传 Key、接口地址或原始响应。自定义来源需要相同配置。自定义明细和套餐文本不共享，接管后使用本客户端自己的授权。演示和测试窗口不参加采集。

自动接管时，Electron 会检查同目录的 `quota-last-poll-v1`。文件只记录格式版本、最近一次成功采集的时间和刷新间隔。尚未到下次刷新时间时，窗口保留已有数据并标明采集时间。点击「立即刷新」可提前查询。冷启动或记录无效时直接查询。

自动刷新遇到网络中断、超时、HTTP 408 或常见服务器错误（500、502、503、504）时，最多再试两次，分别等待 2 秒、4 秒。认证失败或请求受限时不立即重试。收到 HTTP 429 和有效的 `Retry-After` 后，当前进程在指定时间前暂停查询该来源。Codex 登录账号变化或额度查询返回 401、403 时，窗口清空旧快照。同一来源、同一历史分组在 30 秒内返回相同数据时，不重复写入历史。

## 安装

从 [GitHub Releases](https://github.com/Moyf/quota-deck/releases) 下载对应安装包：

- Windows x64：运行 `.exe` 安装程序，然后在开始菜单打开 Quota Deck。安装程序未签名。
- Windows x64 便携版：下载 `Quota-Deck-*-portable.zip`，解压后运行「Quota Deck」文件夹里的 exe，无需安装。
- macOS：Apple Silicon 选 `arm64`，Intel 选 `x64`。打开 `.dmg`，将 Quota Deck 拖入「应用程序」。应用仅使用临时签名（ad hoc），未使用开发者证书或公证；首次启动可能被 Gatekeeper 拦截，确认下载来源后可在「系统设置 → 隐私与安全性」选择「仍要打开」。

开发构建可从 [Actions](https://github.com/Moyf/quota-deck/actions/workflows/desktop-packages.yml) 对应运行的 Artifacts 下载。

## 快速开始

1. 安装 [Codex CLI](https://developers.openai.com/codex/cli/)，运行 `codex login` 并使用 ChatGPT 账号登录（不是 API Key），再打开 Quota Deck。应用默认读取 `~/.codex/auth.json`。设置 `CODEX_HOME` 后读取该目录的 `auth.json`。若指定了 `QUOTA_DECK_HOME_DIR`，则只读取该目录下的 `.codex/auth.json`。应用不会刷新或修改登录文件；如果登录仅保存在系统凭据库中，当前版本无法读取。
2. 如需同时显示 **GLM Coding Plan**，在「设置 → 供应商 → GLM Coding Plan → 配置 API」保存 Key。环境变量 `GLM_API_KEY` 优先；Linux 源码运行请使用环境变量。
3. 点击齿轮或按 `Shift+F10` 打开设置。右键小组件或托盘图标可打开同一份快捷菜单。

## 支持的功能

- **额度一眼看清**：显示套餐、使用量、重置倒计时和时间进度。Codex 还显示重置券和到期提示。
- **查看用量趋势**：Codex 周额度默认按天分隔，在「图表 → 图表显示」中可选「显示上周用量」。余额趋势图和消耗速率图可独立开关；速率图可叠加每日消耗量或预测线。
- **调整预测**：在「图表 → 图表显示」中开启相应图表后，选择余额预测线或消耗预测模式。消耗预测的「均摊」按剩余时间平均分配额度，「高级」按历史同时段消耗分配，历史不足时回退到均摊。可在「图表 → 计算参数」中实时调整并重置参数。
- **桌面置顶**：卡片可拖动排序、折叠或隐藏；支持浅色、深色和跟随系统。

### 视图与周报

- Codex 周期内有可用的到期券时，周额度标题旁显示「整周 / 券前」。右键「Codex」或设置的「图表显示」也能切换。券前视图放大周期起点到最近一张券到期的时间段。蓝线仍为实测，金线沿用自然重置目标，只显示到券到期。每次到期会改用下一张有效券，没有可用券就显示整周。
- 右键「Codex → 上周用量周报」打开独立窗口，可将完整周报保存为 PNG。各窗口按本期开始前的 168 小时分别统计，缺少连续观测的日期显示「无记录」。图片包含日期和用量，分享前请核对。
- 解锁时，窗口随内容收展，自动高度上限为当前屏幕工作区的四分之三。仍可手动调整，内容超出时滚动查看。工具栏默认随鼠标移入浮现，在「通用 → 窗口」关闭「浮动状态栏」可固定在底部。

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
