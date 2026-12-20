# Quota Deck · Windows GPUI 预览版

这是可选的 Windows x64 客户端。从 v0.5.0 起，Windows 和 macOS [正式版](../README.md#安装) 使用 Tauri。本 fork 在 `split/gpui` 单独维护原生客户端，直接跟进 `main` 的四个 Rust 库。GPUI 用 Rust 原生绘制，运行时无需 Electron、Node.js 或 WebView2。

## 试用与回退

1. 在仓库 Actions 中选择 **Quota Deck GPUI**，找到对应提交通过的构建，下载 `quota-deck-gpui-win-x64`。如果下载的是 ZIP，解压后只需保留 `quota-deck-gpui.exe`。没有对应产物时可在本地构建。
2. 支持采集协调的 Windows 客户端共用数据目录时，先连接的客户端采集。GPUI 跟随端显示「只读跟随」，每 30 秒或手动刷新时尝试接管。自动接管会等上一个采集端的刷新间隔结束，手动刷新可以提前查询。Codex 使用同账号历史，GLM 和匹配配置的自定义额度窗口只通过本机管道共享显示值，保留采样时刻。使用不同数据目录的旧版不能共用采集锁，切换前请先退出。想先看界面且不查询真实额度，可使用下方的调试示例。
3. 正常启动 EXE 并取得采集权后会查询已配置的服务，读取可归属的历史。右键挂件或托盘图标调整显示，在「设置」里管理自定义供应商。隐藏窗口后程序仍在托盘运行。
4. 回退时从托盘退出 GPUI，重新打开 Tauri。窗口位置、主题和图表偏好由各端独立保存。

## 数据目录与账号

Windows 默认与 Tauri 0.5.0 共用 `%LOCALAPPDATA%\io.github.moyf.quota-deck-rust\profile`。两端使用同一份历史、供应商配置和采集锁。若指定 `QUOTA_DECK_USER_DATA_DIR`，请两端指定相同的绝对路径。原来的 Electron 和旧版 GPUI 使用 `%APPDATA%\quota-deck-community`，不会自动迁移或覆盖。

两端通过相同的 Windows 凭据管理器条目保存 GLM 和自定义供应商密钥。更换、忘记或撤销会影响另一端。不会自动导入旧 fork 的独立凭据。更换数据目录不能隔离凭据。详见[数据与隐私](../docs/data-and-privacy.md)。

## 连接账号

- **Codex** 使用本机 Codex CLI 的 `auth.json`。只保存在系统凭据库中的登录信息无法直接读取。
- **内置 GLM** 在「设置 → 供应商 → GLM Coding Plan」输入 Key 并保存。只管理 Windows 凭据，已有 GLM_API_KEY 仍优先。应用不加载 .env。
- **自定义供应商** 打开「设置 → 供应商」。没有配置时直接填表，有配置时点「＋ 添加供应商」。输入名称、HTTPS GET 额度接口和已用字段路径（如 data.used_percent）。已用值是 0–100 的百分比时总量留空。若按次数计量，分别填 data.used 和 data.total 等实际字段。需要图表时勾选周期选项并填写 Unix 重置时间字段及小时数。可编辑主窗口、周窗口和月窗口，删除前需确认。修改连接目标后要重新授权。高级映射继续通过 JSON 管理，可参考[配置示例](../examples/README.md)。配置保存在用户数据目录的 extra-providers.json，不含 Key。
- **授权** 保存配置后选「核对目标」，确认网址、认证请求头和解析地址后输入或更换 Key，点「保存并授权」，再点「测试连接」。目标变化时重新核对。要停止授权，选「撤销并忘记 Key」。此流程使用 Windows 凭据管理器，不依赖 Electron 的授权状态。

## 上周用量

从 Codex 右键菜单或设置的图表页打开「上周用量与导出」。周报使用各额度周期起点之前的 168 小时实测记录，可单独保存 PNG，主挂件继续展示本周。

## 周额度与重置券

右键挂件或托盘图标，在「Codex」中选择「整周视图」或「重置前视图」。本周有可用券到期或提前重置公告时，周额度标题行也会显示切换按钮。重置前视图从本周起点画到最近的有效截止；到点后取下一个，没有时恢复整周。余额、消耗、刻度、游标与倒计时共用该终点，暂时收起日累计。自适应预测以终点的重置券为目标时，金色横虚线表示目标均速。视图不改历史、自然周期、预测目标或实际耗尽估计。

在「设置 → 图表 → Codex 提前重置」填写公告时间并保存或移除。当前原生编辑器使用带固定 UTC 偏移的完整时间，例如 `2027-01-02T08:00:00-08:00`；固定 PST 为 `-08:00`，北京时间为 `+08:00`。地区选择和按目标日期自动计算夏令时尚未接入，不要把夏季洛杉矶时间直接当作固定 PST。保存后显示本地时间供核对。

公告按当前配置目录、账号和工作区隔离，保留未来周的设置；自然截止漂移或换周不会删除公告，尚未进入所属周时不裁当前图。过期公告停止生效，编辑窗口保存/移除前再次检查原账号。没有可信账号分组的只读跟随端不借用上次账号的设置。GPUI 设置保存在自己的窗口偏好文件，目前不与 Tauri 提前重置表单同步。

本轮的固定偏移输入与裁剪逻辑需通过 Windows CI/实机交互验证；不把开窗冒烟当作日期输入、跨账号或跨周完整验收。

## 设置与预测

同一 Windows 会话内再次启动同版本 GPUI，会唤起已有挂件。调试示例和冒烟测试单独运行。

- 「通用」可选跟随系统、深色或浅色。挂件正文字号可在 10–28 px 间调整，默认 15 px。
- 「图表」中，离线判定按采样间隔的倍数断开记录，默认 1.5 倍。速率统计半径默认 30 分钟。余额预测默认按周期自动选择回看时长，也可指定 1–168 小时。重置计算参数会恢复这些默认值。

按 Shift + F10 或点击齿轮，在通用、图表、供应商和关于之间切换。设置窗记住上次页面，供应商页可查看更新时间及失败提示。图表页支持蓝线平滑和计算参数重置。选「高级预测」可按本地时段和实际观测时长分配剩余额度，默认回看 14 天，平滑半径 90 分钟，权重半衰期 3 天。默认高级。自适应档优先参考最近三天的作息，长周期按覆盖度学习工作日、周末和最多八周的分时规律。详见[共享预测规则](../rust-forecast/README.md)。可调节临期过渡时长和周额度的到期券目标。金色区域表示从现在到目标时刻的消耗指导。浮标跟随鼠标，靠近窗口边缘时自动换边。悬停金色区域可查看这段时间内的总量和所需均速。悬停绿线可看指向时刻的余额、计算跨度及预计耗尽或重置结果。

## 如何读图

- **余额图** 的绿色实线表示实测余额。灰色连接和回溯至 100% 的区域仅供显示，不写入历史。绿虚线估算何时耗尽或重置时还剩多少。周窗口优先看最近 24 小时的降幅。历史满 12 小时可提前估算，满 4 小时且采样充分、消耗分散时也可出线。未满 24 小时的悬停提示标「初估」。5 小时窗口看最近一小时，要求同一周期内至少三个连续有效点。详见[预测条件和悬停验收](../docs/balance-forecast-interaction-plan.md)。
- **消耗图** 的蓝线表示实测速率。Codex 金线可选关闭、均分、高级或自适应，只分配重置前的剩余额度，不改变蓝线或余额预测。计算在本机完成，预测结果不落盘。
- **每日消耗量** 可显示累计百分比或每小时速率。跨本地午夜的有效区间按时长拆分，断档和重置不计入。上周统计在独立周报中查看，不改变当前图表。

## 在 Windows 构建

安装支持 Rust 2024 edition 的稳定版 MSVC 工具链、Visual Studio C++ 构建工具和 Windows SDK（含资源编译器）。在仓库根目录执行所需命令。

```powershell
# 交互示例，仅调试构建支持。使用合成数据，不保存窗口偏好
cargo run --locked --manifest-path gpui-desktop/Cargo.toml -- --fixture-test
# 正常运行，使用本机账号
cargo run --locked --manifest-path gpui-desktop/Cargo.toml
# 构建单文件 EXE，内嵌图标和 MIT 许可
cargo build --locked --release --manifest-path gpui-desktop/Cargo.toml
```

默认输出为 `gpui-desktop\target\release\quota-deck-gpui.exe`。请勿把 `--fixture-test` 用在发布版上，发布版会忽略该参数。CI 用 `--smoke-test` 短暂开窗并退出。桌面验收可加 `--test-secondary-display` 选择副屏。

## 开发与验证

| 目录 | 职责 | 从仓库根目录单独验证 |
| --- | --- | --- |
| [rust-core](../rust-core/) | 采集、认证、账号归属、历史读写 | `cargo test --locked --manifest-path rust-core/Cargo.toml --features providers` |
| [quota-model](../quota-model/) | 分段、实测速率、每日消耗、上周区间、供应商采样、窗口能力声明 | `cargo test --locked --manifest-path quota-model/Cargo.toml` |
| [rust-forecast](../rust-forecast/) | 余额预测、回溯、推荐速率和四档消耗预测 | `cargo test --locked --manifest-path rust-forecast/Cargo.toml` |
| [quota-app](../quota-app/) | 刷新、窗口分析和缓存 | `cargo test --locked --manifest-path quota-app/Cargo.toml --features providers` |
| [gpui-desktop](./) | 原生窗口、设置、绘制、命中检测、定时器和后台任务 | `cargo test --locked --manifest-path gpui-desktop/Cargo.toml` |

每个目录独立锁定依赖。改动库的依赖时也要检查调用方的锁文件。修改共享数据或业务规则时，按[双端对照清单](../docs/quota-deck-gpui-parity.md)核对两个客户端。Windows 构建和开窗检查不能代替桌面交互验收。

## 单文件体积实验

Windows x64 上，对[历史提交 `1a77967`](https://github.com/jingkewsword/quota-deck/commit/1a77967) 的静态 VC 运行库 release 做了一次本机对照：常规 `opt-level = "s"` 为 20,932,608 字节；临时启用 Thin LTO 和单代码生成单元后为 19,058,176 字节。优化版的隔离合成数据启动检查通过，尚未完成真实数据、不同设备或性能对比；不能以启动通过代替界面验收。该实验未修改默认发布配置：

```powershell
$env:RUSTFLAGS = '-C target-feature=+crt-static'
$env:CARGO_PROFILE_RELEASE_LTO = 'thin'
$env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '1'
cargo build --locked --release --manifest-path gpui-desktop/Cargo.toml
```

这些环境变量只应在用于构建的独立 shell 进程中设置。更换编译配置会重新编译依赖并增加缓存；Windows 图形和系统 DLL 仍由操作系统提供。
