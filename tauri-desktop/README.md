# Quota Deck Tauri 参考版（Windows x64）

Tauri 客户端通过 WebView2 显示原有 HTML、CSS 与 SVG 图表，无需 GPUI。构建时用 Node.js 准备界面资源，运行时无需 Node.js。正式版仍为 Electron。

## 运行

先安装 Windows 的 Rust MSVC 工具链、Node.js 及 WebView2。进入本目录，运行：

```powershell
node prepare.mjs
node --test web/bridge.test.cjs
cargo test --locked --bin quota-deck-tauri
npx --yes @tauri-apps/cli@2.13.0 dev
npx --yes @tauri-apps/cli@2.13.0 build
```

默认离线等待连接，不显示示例额度。合成演示仅供 `--smoke-test` 开窗检查。只有显式点击「连接」才读本机 `CODEX_HOME`（未设置时为 `~/.codex`）中的文件式登录并开始网络刷新。GLM 可在设置中保存或删除 API Key，使用 Windows 凭据管理器且不回填。若启动进程设置了 `GLM_API_KEY`，环境变量仍优先。内置接口与 Electron 当前使用的一致，未公开的额度端点仍可能改变。认证头只发给对应固定 HTTPS 域名，不跟随重定向。

设置分为通用、图表、供应商和关于四页，记住最近页面。按 Shift + F10 或点击齿轮打开。图表页选择「复杂 → 近期加权」后可调历史天数、时段平滑半径和权重半衰期。默认仍使用日历算法。悬停预测线显示指向时刻的值，余额提示包含真实回看时长。Codex 平滑设置立即生效，自定义供应商在下一次正常刷新时更新。

## 接口与维护

- [rust-core](../rust-core/) 管理采集、认证、授权与按成员和工作区隔离的历史。刷新返回显示数据，历史快照留在本地 Rust 进程内。断开连接会清空本次图表缓存。
- [quota-model](../quota-model/) 处理分段、实测速率、每日消耗、上周 168 小时、余额外推及供应商内存样本。周窗口满 24 小时使用全天算法，满 12 小时可提前估算，4 至 12 小时还要检查实测覆盖和消耗分布。5 小时窗口要求最近一小时连续采样。
- [rust-forecast](../rust-forecast/) 单独提供 Codex 金线计算。设置中可选择关闭、简单、均分、复杂。切换档位和按分钟更新只会读取当前快照，旧的异步结果不会覆盖新视图。
- [charts.rs](src/charts.rs) 将结果转换为时间戳和实际数值。前端保留坐标映射、悬停和贝塞尔绘制。[prepare.mjs](prepare.mjs) 只适配生成目录里的渲染器，源文件不会改写。更新 Electron 时如遇适配点变动，构建会报错，需对照新渲染器检查数据接口。
- 在同一账号与数据目录下只运行一个采集端。自定义供应商的 Key 和授权由 Windows 凭据管理器保存，切换 Rust 前端前请核对已有授权。切回 Electron 时先退出托盘，无需转换历史。

## 对照范围

| 功能 | Rust 预览状态 |
|---|---|
| Codex / GLM 额度、MCP、到期明细 | 已移植；真实服务尚需人工验收 |
| 自动刷新、置顶、拖动缩放、主题、显示顺序、折叠及设置记忆 | 已实现；需要 Windows 真机验证行为一致 |
| Codex 历史与预测 | 沿用原有 Codex 账户分组和 JSONL，图表调用共享 Rust 模型 |
| 原版设置和历史 | 「沿用原版显示设置」只读继承支持的布局选项，不搬坐标和密钥；历史在原文件就地续写，不覆盖旧行。 |
| Windows 托盘与窗口位置 | 托盘点击重新显示，菜单可刷新或退出；关闭面板隐藏，位置和尺寸随关闭或退出保存，拔掉副屏后恢复到主屏。待 Windows 实机验收 |
| 自定义供应商 | 已接入授权后自动刷新、Windows 凭据管理器、独立余额／消耗图、可选明细及网站入口。测试只用合成数据；不自动导入旧密钥。 |
| macOS | 未移植 |

## 在 Electron 和预览版之间切换

- 设置里的「沿用原版显示设置」读取原来的 `layout.json`：默认目录为系统漫游应用数据下的 `quota-deck-community`，也遵循显式设置的绝对路径 `QUOTA_DECK_USER_DATA_DIR`。只复制支持的显示选项，不共享写入。
- 「自定义供应商」读取原版 JSON。选「核对地址」查看 HTTPS 地址、认证请求头名称和 DNS 结果；它不请求额度接口。确认目的地后手动重输一次 Key，点「保存并授权」，Key 及网络绑定交给 Windows 凭据管理器。连接后按已有刷新间隔自动查询授权来源；无需每次重新输入。请求目标、认证方式或 DNS 地址集合变更会阻止向新目的地发送 Key。已显式确认的 RFC 1918 私网地址可用，但禁止回环、链路本地等，不用代理或重定向。忘记 Key 会停止刷新并清空该卡片的本次历史。余额图与速率图仍只存内存。
- 原 Electron 手输 Key 由 safeStorage 使用系统加密保存；GLM 可使用既有环境变量或用户自管的 `.env`，其他来源可使用指定进程环境变量。Rust 保留 GLM 环境变量支持，自定义供应商迁移可重输 Key；不读取、改写或承诺保护用户自己的 `.env`，不尝试解密 Electron 密钥。Rust 已保存项只依靠 Windows 凭据管理器保护，不再另套一层应用加密。
- Windows 预览版继续读取同一份 Codex 登录，在原目录就地读取并续写 `quota-history.jsonl`（支持 `QUOTA_DECK_USER_DATA_DIR` 的绝对路径）。保留原版 `historyScope`、采样间隔及记录字段；只加载当前成员/工作区的记录，不迁移未分组历史、不重写旧行。旧 Rust 预览的独立历史文件保持原状，不混入原版历史。
- 只使用 Quota Deck 自己的 `history-scope.enc` 和原版 Windows DPAPI 封装来重建分组标记，不导出密钥、不读取 Electron 的供应商凭据。旧历史有内容但分组密钥丢失/不可读时，继续显示实时额度但停止历史读写。完成升级请退出旧 Electron 进程，避免同时采样；Windows 在续写时拒绝并行写入。Linux/macOS 不接管 Windows 历史。
- 共享核心的兼容性验证使用 Electron 45.3.2 生成合成历史，Rust 读旧行并追加且验证旧文件前缀不变；反向验证 Electron 能读 Rust 首次启动生成的分组和记录。测试中的 Electron 不随发行包分发。

通过等价验收前不要把它当作正式升级。Windows 本机凭据与真实服务需要验证；自定义供应商合约使用合成数据。
