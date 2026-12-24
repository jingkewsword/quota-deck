# GPUI 需求记录

Windows GPUI 在 fork 独立推进，实现在 [#14](https://github.com/jingkewsword/quota-deck/pull/14)。这里记录与正式客户端的功能差距及验收状态。优先复用共享 Rust 数据和计算层，GPUI 独立实现界面。

## 本轮跟进

| 顺序 | 项目 | 验收 |
| --- | --- | --- |
| 1 · Windows CI 通过 | [历史导入和离线回显](https://github.com/Moyf/quota-deck/pull/45) | 本机直接采集已接通历史点；[Windows x64 构建和合成数据开窗通过](https://github.com/jingkewsword/quota-deck/actions/runs/50563909480)。用同一份带真缺采和短尾实时点的半小时历史，分别核验直采实耗线、断网重启回显和双端跟随；当前跟随状态帧仅携带实时读数。 |
| 2 · 固定偏移版本已推 | [重置前视图（上游合入 #47）](https://github.com/Moyf/quota-deck/pull/47) | 从已有券前视图扩展：以本周最早有效的券到期或一次性提前重置为终点，过期后取下一有效时间，否则恢复整周。余额图、实耗图、刻度、提示与倒计时使用同一终点；[#14 实现](https://github.com/jingkewsword/quota-deck/commit/a17ccdfd90293791db934f5ad1d382a85909221f) 支持固定 UTC 偏移（PST −08:00），地区夏令时选择器待补；Windows 界面待验。实耗历史、自然周期及实际耗尽估计保持原值。 |
| 2a · 已接存储，待验 | [提前重置设置跨周保留 #51](https://github.com/Moyf/quota-deck/pull/51) | 独立于视图验收。核对设置按账号和工作区隔离；自然截止漂移一秒或换周不删除公告；未来周的公告可编辑，但在进入该周前不裁当前图。到期和手动清除分别核验。以合入提交 [`f3fdbe7`](https://github.com/Moyf/quota-deck/commit/f3fdbe786c074c4e5718f1cf3b80b87283d21148) 的存储规则为准。 |
| 3 · 待核验 | [周期开始标记](https://github.com/Moyf/quota-deck/pull/40)、[八周报告](https://github.com/Moyf/quota-deck/pull/30)、[自定义周期／自然日](https://github.com/Moyf/quota-deck/pull/34) | 对照已有 GPUI 周报、PNG 导出与共享周期分类，只补实际缺口。 |
| 3a · 周报待核验 | [PNG 快照的账号隔离](https://github.com/Moyf/quota-deck/pull/30) | 保留已有 PNG。源码发现：同账号刷新可能丢弃正在打开的快照，已开周报保存前未复核账号。用共享 `Snapshot.report_owner` 和本地版本区分：同账号刷新保持可用；换号或退出后隐藏旧报告、拒绝尚未提交的保存，切回原账号不恢复旧窗口数据；已经接收的写入可完成。先用合成账号核验，Windows 文件对话框待验。 |
| 独立 | [自适应用量建议 #27](https://github.com/jingkewsword/quota-deck/pull/27) | 先稳定共享实现：预测按实际消耗验收，建议按显示规则验收。 |
| 等基线 | [Windows 便携更新](https://github.com/Moyf/quota-deck/pull/38) | 共享更新基线稳定后，再评估 GPUI 单 EXE 的签名和升级验证。 |

## 余额图的周期变化与回升提示

目前余额回升处有竖线和菱形。希望鼠标移到标记上时，优先显示该事件的时间、前后余额和增加的百分点。移开后恢复普通读数。

- 区分按期重置、提前进入新周期、提前恢复满额和一般回升。只能确认周期变化时显示“进入新周期”。原定重置时间与观测时间分开显示。不能凭周期变化或可用券减少认定使用了重置券。
- 缺测时用空心标记，显示两次观测的月日和时分。一般回升不超过 1 个百分点时弱化标记，仍可悬停。新周期首次观测的余额可能更低，此时只画点。
- 复用共享历史分类，在转换坐标前保留事件原始值。可用视区前一条采样判断周期边界，不计入当前曲线或消耗。图表无需额外请求供应商接口。
- 用合成历史检查当前周期、上周、券前裁剪、跨日缺测、重复时间戳和离开图表后提示消失。重点检查周期切换后首次采样低于上次余额的情况。

## 已有对照项，待核验

以下项目来自 [#14 的功能对照](https://github.com/jingkewsword/quota-deck/blob/08f0613/docs/quota-deck-gpui-parity.md)。以当前 GPUI 预览复核，再决定是否需要补功能。

- 对照 Tauri 检查四边贴边迷你条、用量与余量切换、进度条时间差提示。
- 在不同缩放的屏幕间移动窗口，检查折叠、展开和切换状态栏后，最后一行及券信息能否完整显示。
- 用隔离的合成数据验证双端同时运行时的只读跟随、采集端退出后的接管，以及是否重复写入历史。
