# Quota Deck · GPUI 原生显示端

独立 Windows 分支，目标是替换显示端而不改变额度数据格式、样式和交互契约。首次切片不是完整替代版：Tauri 分支和四档预测分支保持独立。

```powershell
cd gpui-desktop
cargo test --locked
cargo run --locked
cargo run --locked -- --smoke-test
```

使用已锁定的 GPUI Kit + Zed GPUI 渲染器。运行不需要 Electron、Node.js 或 WebView2。默认显示合成数据，不访问凭据、不联网、不写历史；明确点击「连接」后手动刷新 Codex 和 GLM，使用与 Rust＋WebView 版共享的 Rust 服务（同一认证、端点、凭据目标、账号/工作区检查和 JSONL 写入），请先退出其他版本。未设置目录覆盖时沿用原版 Windows 漫游应用数据目录。

已接通透明无框窗口、Codex 双窗口、GLM 额度及 MCP、余额进度、重置提示、图表开关、明暗切换和带断档的原生余额折线。此切片只绘制实测折线，不把预测或速率简化另算后冒充原版。未验用户真机上的透明边缘、拖动、缩放和视觉布局。

达到替换条件之前还需：

- 用同一份合成输入比对原版和 GPUI，逐项保留余额曲线、速率、重置/推荐线、预测、悬浮提示及断档语义，在 GPUI 共用计算结果而不是另立规则。
- 保留置顶、托盘、锁定、八向缩放、混合 DPI、位置和主题持久化，并验证原有操作。
- 接入自动刷新、到期明细、旧设置与凭据，以及原版自定义供应商功能；单次查询不算等效。
- 比较原生 Windows 构建的分发体积、工作集和闲置 CPU，不能用 WebView 版尺寸代替。

## 堆叠开发

这个分支的 PR 以 `feat/rust-rewrite` 为目标，差异仅包含新界面和它的构建验证。查询、认证、数据契约及历史写入先改下层 Rust PR；GPUI 合入下层分支的更新后，重新跑模型测试、Windows 编译和无凭据启动。GPUI 不维护第二套存储或接口。

下层合入后，把上层 PR 改到下层的合并目标，再核对 Files changed 仍只有 GPUI 文件。若下层使用 squash，先让上层基于下层的实际合并结果重对齐。

## 四档消耗预测（堆叠在 GPUI 层之上）

「预测」里选择关闭、简单（默认，沿用原来略起伏的虚线）、均分或复杂。用同一份旧版计算源生成消耗图的折线，已有余额图和历史文件不变。历史不足或没有有效模式时退回均摊。显示线在运行中按分钟重算，不保存预测结果，不请求网络。仅取一个本地设置键 `rateForecastMode`（若 GPUI 未保存设置，先尝试沿用原版已有设置）；不写原版配置。

`forecast/{format,history}.js` 锁定自 [Web 四档分支的 81426a9](https://github.com/jingkewsword/quota-deck/commit/81426a9653c136611c9646ec3ebd986c635acedf)，移除 Node 文件读取后只跑原计算。内嵌 QuickJS 无 Node、WebView 或网络/文件绑定，运行有时间和内存上限，绘图使用 GPUI。共享 Rust 后端只在传给显示层的现有采样中保留已验证的计划标签及 5 小时封顶标记；JSONL 的写入不变。
