# Quota Deck · GPUI 原生显示端

独立 Windows 分支，目标是替换显示端而不改变额度数据格式、样式和交互契约。首次切片不是完整替代版：Tauri 分支和四档预测分支保持独立。

```powershell
cd gpui-desktop
cargo test --locked
cargo run --locked
cargo run --locked -- --smoke-test
cargo run --locked -- --fixture-test
```

调试构建的 `--fixture-test` 用合成数据保持窗口打开，供手动交互验收；不查询或写入真实历史，也不保存界面偏好。发布构建不启用该模式。测试需要在副显示器打开时可加 `--test-secondary-display`。

使用已锁定的 GPUI Kit + Zed GPUI 渲染器，运行不需要 Electron、Node.js 或 WebView2。正常启动即使用与 Rust＋WebView 版共享的 Rust 服务查询真实额度和已归属的历史；缺少凭据或查询失败时显示相应状态。合成数据仅用于 `--smoke-test`。请先退出其他版本，避免同时采样；未设置目录覆盖时沿用原版 Windows 漫游应用数据目录。

当前代码已接入无框窗口、Codex 和 GLM 卡片、已授权的额外供应商、余额历史与条件式预测、实测速率与推荐线、卡片折叠、主挂件快捷菜单和独立设置窗。两张图及其参考线分别控制，四档预测由上层 #3 增加。Windows 可切换置顶和锁定，关闭或点「隐藏」进入托盘。本机已确认关闭主挂件的 DWM 非客户区绘制后，卡片外的矩形底盘消失；拖动、菜单、新图表和布局仍需真实 Windows 桌面对照验收，当前功能尚不足以替代 Electron 版。

达到替换条件之前还需：

- 用同一份合成输入比对原版和 GPUI，逐项保留余额曲线、速率、重置/推荐线、预测、悬浮提示及断档语义，在 GPUI 共用计算结果而不是另立规则。
- 验证八向缩放、混合 DPI、位置和主题持久化，以及置顶／托盘的真机交互。
- 已复用 #1 的授权清单、定期刷新和供应商图表（额外供应商仅内存采样）。先在 #1 参考界面配置 Key 和授权，并退出 #1，再启动 GPUI；GPUI 不读取旧 Electron 凭据，也不读 .env。GPUI 内的凭据配置和完整供应商视图仍未移植；券到期明细已接入显示，尚需同原版验收。
- 比较原生 Windows 构建的分发体积、工作集和闲置 CPU，不能用 WebView 版尺寸代替。

## 堆叠开发

这个分支的 PR 以 `feat/rust-rewrite` 为目标，差异仅包含新界面和它的构建验证。查询、认证、数据契约及历史写入先改下层 Rust PR；GPUI 合入下层分支的更新后，重新跑模型测试、Windows 编译和无凭据启动。GPUI 不维护第二套存储或接口。

下层合入后，把上层 PR 改到下层的合并目标，再核对 Files changed 仍只有 GPUI 文件。若下层使用 squash，先让上层基于下层的实际合并结果重对齐。

具体功能清单、历史审计快照和验收步骤见 [GPUI 原版功能对照与验收](../docs/quota-deck-gpui-parity.md)。

## 单文件体积实验

Windows x64 上，对提交 `1a77967` 的静态 VC 运行库 release 做了一次本机对照：常规 `opt-level = "s"` 为 20,932,608 字节；临时启用 Thin LTO 和单代码生成单元后为 19,058,176 字节。优化版的隔离合成数据启动检查通过，尚未完成真实数据、不同设备或性能对比；不能以启动通过代替界面验收。该实验未修改默认发布配置：

```powershell
$env:RUSTFLAGS = '-C target-feature=+crt-static'
$env:CARGO_PROFILE_RELEASE_LTO = 'thin'
$env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '1'
cargo build --locked --release
```

这些环境变量只应在用于构建的独立 shell 进程中设置。更换编译配置会重新编译依赖并增加缓存；Windows 图形和系统 DLL 仍由操作系统提供。
