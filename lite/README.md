# Quota Deck Lite · Windows x64 移植实验

目标：用系统 WebView2 替代随包分发的 Chromium / Node；保留原始卡片界面，验证 Codex 基础挂件的分发体积。Electron 版仍可按根 README 使用。

## 目前覆盖
- 复用 `desktop/index.html`、CSS、格式计算与 renderer。构建时复制原文件，避免维护两份 UI。
- Codex 当前余额、窗口重置倒计时、重置券数量，手动刷新和每 5 分钟刷新。
- 透明、置顶配置；原生窗口拖动与缩放；锁定仅固定位置和大小，不是鼠标穿透。
- 启动只显示合成数据；点击「连接 Codex」后才读取 `CODEX_HOME` 或 `~/.codex/auth.json`，通过与上游相同的非公开用量接口只读查询。凭据不进入 UI、不写入日志，不跟随 HTTP 重定向；本项目不会登录或刷新认证。切回演示即停止轮询。
- 不含 GLM、自定义供应商、历史曲线/预测、重置券到期明细、设置和窗口位置持久化；目前未对 macOS、Linux 做发布支持。没有进行真实账号查询。

## 构建
在 Windows x64 的项目根目录，用 Node 22+、Rust stable 和 Visual Studio C++ Build Tools：

```powershell
node --test lite/bridge.test.cjs
cargo test --locked --manifest-path src-tauri/Cargo.toml --no-default-features
npx --yes @tauri-apps/cli@2.13.0 build -- --locked
```

单文件 `src-tauri/target/release/quota-deck-lite.exe` 可自行压成 ZIP。便携版要求目标机已有 WebView2；NSIS 配置缺少运行时时下载引导程序，不捆绑 WebView2。手动 workflow 可输出 Windows 包和字节对比，不发布 Release。

## 如何判断维护成本
- **单维护 Lite 比双维护便宜。** 当前两套壳并存：并没有复制 UI，但上游 renderer 的状态接口一变就必须同步 JS bridge，且 Codex 配额解析需要与上游保持一致。每次改动至少跑 bridge 与解析测试，再用 Windows 验收透明、拖动、多屏缩放。
- **最难维护的不是 Rust 语法。** 是额度接口无公开兼容保证，以及账户历史隔离、钥匙串与非 Windows 窗口行为。如果之后要追平全量功能，建议先和上游共享一份脱敏 JSON 测试契约，避免两套规则随更新分叉。
- **体积比较不等于等功能比较。** 原版 v0.2.0 x64 便携 ZIP 是 267,500,761 B，安装包 121,779,166 B。Lite 的范围小于原版，比较时应同时写明功能差异和 WebView2 前提，不能靠下载体积推断内存。

来源：Moyf/quota-deck，MIT，基线提交 561d9165125ed897cedad69e3605dc2820c6111b。保留上游许可证和 UI。

### 现有 Electron 包无需重写也能先减一截

实拆 v0.2.0 Windows 便携 ZIP：保留了原始 `electron.exe` 和重加图标的 `Quota Deck.exe`，两个都是约 238.5 MiB 的可执行文件。仅从一份 ZIP 副本移除 `electron.exe`，完整 ZIP 校验通过，体积从 267,500,761 B 到 158,706,686 B（255.11 → 151.35 MiB，减 40.67%）。这只验证了文件完整性，未在 Windows 验证剔除文件后启动；上游打包逻辑保持原样。原包的 `resources/app/` 合计 515,158 B 解压、329,841 B 压缩，主要重量不在功能代码。

### Lite Windows 首次交叉构建

x86_64-pc-windows-gnu，Rust 1.100.1，Release / custom-protocol。便携包包含应用、WebView2Loader.dll 和许可证：3,106,370 B（2.96 MiB），解压 7,802,536 B（7.44 MiB）。相比原便携 ZIP 少 98.84%，相比只剔除重复文件的 Electron ZIP 少 98.04%。目标机仍需系统 WebView2。Rust 解析测试 3 项、JS bridge 测试 4 项通过；没有 Windows GUI/真实账号测试和 Lite NSIS 测量。
