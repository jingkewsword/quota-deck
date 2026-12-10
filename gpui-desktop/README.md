# Quota Deck · GPUI 原生显示端

独立 Windows 分支，目标是替换显示端而不改变额度数据格式、样式和交互契约。首次切片不是完整替代版：Tauri 分支和四档预测分支保持独立。

```powershell
cd gpui-desktop
cargo test --locked
cargo run --locked
cargo run --locked -- --smoke-test
```

使用已锁定的 GPUI Kit + Zed GPUI 渲染器。运行不需要 Electron、Node.js 或 WebView2。默认显示合成数据，不访问凭据、不联网、不写历史；明确点击「连接」后手动刷新 Codex 和 GLM，使用与 Rust＋WebView 版共享的 Rust 服务（同一认证、端点、凭据目标、账号/工作区检查和 JSONL 写入），请先退出其他版本。未设置目录覆盖时沿用原版 Windows 漫游应用数据目录。

已接通透明无框窗口、Codex 双窗口、GLM 额度及 MCP、余额进度、重置提示、图表开关、明暗切换和带断档的原生余额折线。Windows 可切换置顶和锁定，关闭或点「隐藏」进入托盘；托盘单击恢复，菜单可刷新、退出。置顶与锁定设置单独保存。下层 #2 原有余额折线保持不变；本层另接四档消耗预测。原生测试尝试实际切换置顶、创建托盘图标和隐藏/恢复窗口；用户真机的托盘点击、透明边缘、拖动、缩放和视觉布局仍需人工验收。

达到替换条件之前还需：

- 用同一份合成输入继续比对原版和 GPUI，验证现有消耗预测曲线、断档语义，并补剩余的重置标记及悬浮提示。
- 验证八向缩放、混合 DPI、位置和主题持久化，以及置顶／托盘的真机交互。
- 已复用 #1 的授权清单、定期刷新和供应商余额图（仅内存采样）。先在 #1 参考界面配置 Key 和授权，并退出 #1，再打开 GPUI 点击「连接」；GPUI 不读取旧 Electron 凭据，也不读 .env。到期明细、GPUI 内的凭据配置、供应商消耗图及完整视图仍未移植。
- 比较原生 Windows 构建的分发体积、工作集和闲置 CPU，不能用 WebView 版尺寸代替。

## 堆叠开发

这个分支的 PR 以 `feat/rust-rewrite` 为目标，差异仅包含新界面和它的构建验证。查询、认证、数据契约及历史写入先改下层 Rust PR；GPUI 合入下层分支的更新后，重新跑模型测试、Windows 编译和无凭据启动。GPUI 不维护第二套存储或接口。

下层合入后，把上层 PR 改到下层的合并目标，再核对 Files changed 仍只有 GPUI 文件。若下层使用 squash，先让上层基于下层的实际合并结果重对齐。

## 四档消耗预测（堆叠在 GPUI 层之上）

「预测」里选择关闭、简单（默认，沿用原来略起伏的虚线）、均分或复杂。用同一份旧版计算源生成消耗图的折线，已有余额图和历史文件不变。历史不足或没有有效模式时退回均摊。显示线在运行中按分钟重算，不保存预测结果，不请求网络。仅取一个本地设置键 `rateForecastMode`（若 GPUI 未保存设置，先尝试沿用原版已有设置）；不写原版配置。

`forecast/{format,history}.js` 锁定自 [Web 四档分支的 81426a9](https://github.com/jingkewsword/quota-deck/commit/81426a9653c136611c9646ec3ebd986c635acedf)，移除 Node 文件读取后只跑原计算。内嵌 QuickJS 无 Node、WebView 或网络/文件绑定，运行有时间和内存上限，绘图使用 GPUI。共享 Rust 后端只在传给显示层的现有采样中保留已验证的计划标签及 5 小时封顶标记；JSONL 的写入不变。

### Desktop display and settings

The Codex weekly strip follows local calendar days (including short first/last days), emphasizes today, and shows both the reset countdown and the local reset timestamp. The green balance guide follows the original last-24-hour projection when there is sufficient recent history; this is separate from the consumption view. The status strip opens a separate settings window for appearance, chart visibility, the balance guide, and window controls. The individual cards have adjustable opacity; the desktop outside the cards remains transparent.
In this branch, the same settings window also contains the four consumption forecast modes.
