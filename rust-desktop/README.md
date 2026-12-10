# Quota Deck Rust 预览（Windows x64）

这是独立的 Windows Tauri 预览，不替换 Electron。正式发布仍以原版为准。构建时复用原版的 HTML、CSS、渲染器、显示配置校验和 Codex 历史预测算法，运行不需要 Node.js。网络请求、登录文件读取、账户划分与独立历史文件由 Rust 处理。没有外部 WebView 导航、通用 HTTP IPC 或令牌回传。

## 运行

先安装 Windows 的 Rust MSVC 工具链、Node.js 及 WebView2。进入本目录，运行：

```powershell
node prepare.mjs
node --test web/bridge.test.cjs
cargo test --locked --no-default-features
npx --yes @tauri-apps/cli@2.13.0 dev
npx --yes @tauri-apps/cli@2.13.0 build
```

默认显示合成演示；只有显式点击「连接」才读本机 `CODEX_HOME`（未设置时为 `~/.codex`）中的文件式登录并开始网络刷新。GLM 可在设置中保存或删除 API Key，使用 Windows 凭据管理器且不回填。若启动进程设置了 `GLM_API_KEY`，环境变量仍优先。内置接口与 Electron 当前使用的一致，未公开的额度端点仍可能改变。认证头只发给对应固定 HTTPS 域名，不跟随重定向。

## 对照范围

| 功能 | Rust 预览状态 |
|---|---|
| Codex / GLM 额度、MCP、到期明细 | 已移植；真实服务尚需人工验收 |
| 自动刷新、置顶、拖动缩放、主题、显示顺序、折叠及设置记忆 | 已实现；需要 Windows 真机验证行为一致 |
| Codex 历史与预测 | 用新账户隔离存储，复用上游图表算法；不会读取 Electron 的历史 |
| 原版设置和历史 | 「沿用原版显示设置」只读 Electron 的布局设置，继承显示选项但不搬坐标、密钥或历史。原文件不改；Rust 继续写自己的历史。 |
| Windows 托盘与窗口位置 | 托盘点击重新显示，菜单可刷新或退出；关闭面板隐藏，位置和尺寸随关闭或退出保存，拔掉副屏后恢复到主屏。待 Windows 实机验收 |
| 自定义供应商 | 已支持只读打开原版 JSON 中的基础映射并手动查询一次。未覆盖原版的自动授权/刷新、图表、私网等完整功能。 |
| macOS | 未移植 |

## 与 Electron 并行使用

- 设置里的「沿用原版显示设置」读取原来的 `layout.json`：默认目录为系统漫游应用数据下的 `quota-deck-community`，也遵循显式设置的绝对路径 `QUOTA_DECK_USER_DATA_DIR`。只复制支持的显示选项，不共享写入。
- 「读取原版自定义供应商」读同目录的 `extra-providers.json`，不改文件、不发请求。当前支持公开 HTTPS 域名、基础百分比/计数/大小映射、数值型重置时间；不支持旧版宽松转换、私网连接、计划名、明细、网站和独立图表等。出现不支持的映射会报错，不会降级后偷偷查询。手动核对展示的地址、输入该站点的 Key 并点「查询一次」才发请求；不自动读取原版保存的 Key、环境变量或旧授权，不保存这次 Key，也不定时查询。禁用代理和重定向，固定已验证的公网 IPv4 并保留原域名 TLS。
- Codex 登录继续读取同一份本地登录。旧 `quota-history.jsonl` 的分组需原版系统加密的随机密钥和同一成员/工作区才能认领；不能因为同一机器就聚合所有旧记录。未来可做只读兼容或原版导出已归属的记录，不需要整体移动目录。不读、不写 Electron 的密钥文件，也不把未分组旧记录强行归入当前账号。

仍是预览；通过等价验收前不替换 Electron。Windows 本机凭据与真实服务需要验证；自定义供应商合约使用合成数据。
