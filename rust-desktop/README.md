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

默认显示合成演示；只有显式点击「连接」才读本机 `CODEX_HOME`（未设置时为 `~/.codex`）中的文件式登录并开始网络刷新。GLM 从启动进程的 `GLM_API_KEY` 读取。内置接口与 Electron 当前使用的一致，未公开的额度端点仍可能改变。认证头只发给对应固定 HTTPS 域名，不跟随重定向。

## 对照范围

| 功能 | Rust 预览状态 |
|---|---|
| Codex / GLM 额度、MCP、到期明细 | 已移植；真实服务尚需人工验收 |
| 自动刷新、置顶、拖动缩放、主题、显示顺序、折叠及设置记忆 | 已实现；需要 Windows 真机验证行为一致 |
| Codex 历史与预测 | 用新账户隔离存储，复用上游图表算法；不会读取 Electron 的历史 |
| Electron 原有安全存储、授权、历史与布局迁移 | 未移植；不接触 Electron 文件 |
| Windows 托盘与窗口位置 | 托盘点击重新显示，菜单可刷新或退出；关闭面板隐藏，位置和尺寸随关闭或退出保存，拔掉副屏后恢复到主屏。待 Windows 实机验收 |
| 自定义供应商、macOS | 未移植 |

后续优先补带合成数据的旧配置迁移/回滚测试和自定义供应商的安全边界（验证、确认、地址限制、禁止转发凭据）。不要为迁移或功能对齐降低原版安全要求。通过等价验收前不要替换 Electron，也不要把 0.1.0 预览当作等功能发行版。
