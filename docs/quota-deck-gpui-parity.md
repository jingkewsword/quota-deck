# Electron 与 GPUI 共存期间的功能对照

默认客户端和正式发布流程继续使用 Electron。GPUI 作为 Windows x64 预览单独构建。现阶段不设切换日期。是否更换默认下载、支持其他平台和停止维护旧版，分别由维护者在验收后决定。

## 维护同一套行为

- Electron 保留 [desktop](../desktop/) 和 [src](../src/) 入口。Rust 端按[四个模块](../gpui-desktop/README.md#开发与验证)独立构建。两个客户端无需互相安装，也无需共用构建工具。
- 改动供应商字段、身份归属、采样或时间含义时，给出相同的合成输入和期望输出，分别核对两个客户端。在 PR 中标明双端同步、平台特有或待跟进的差异。只改渲染时无需重写另一端。
- [Electron 打包](../.github/workflows/desktop-packages.yml)沿用原有触发方式。针对 `main` 和 `integration/rust-gpui` 的相关 PR 运行 [核心检查](../.github/workflows/quota-deck-core.yml)或 [Windows 预览检查](../.github/workflows/quota-deck-gpui.yml)。仅匹配的分支推送构建上传预览 EXE，不创建正式 Release。
- 试用反馈请注明客户端、提交、Windows 版本、显示缩放和复现步骤。只附可公开的合成数据，避免上传认证文件、原始响应和个人历史。

## 对照与验收

下表按代码入口列出要验证的行为。构建、开窗、真实桌面操作各自记录结果。比较时使用相同数据、配置、窗口宽度与 DPI。

| 场景 | 预览版现状 | 需要验证 |
| --- | --- | --- |
| 启动与刷新 | 正常启动读取本机账号，调试示例使用合成数据 | 无登录、空历史、网络失败、切换账号和工作区均不串用上一身份的快照。核对更新时刻、下次刷新、手动刷新和重试 |
| 历史和回退 | 复用 Windows 历史格式与身份分组，偏好独立 | 用临时目录和合成账号从 Electron 切到 GPUI，追加后切回。逐行核对旧记录、账户隔离和新增记录。每次先退出托盘 |
| GLM 和自定义供应商 | 内置 GLM 凭据入口有差异。已有 JSON 可在 GPUI 设置内核对、授权、测试和撤销 | 按[数据边界](data-and-privacy.md)检查地址变化、撤销和重启。只开消耗图也要有蓝线，两图都开不重复采样。核对各供应商视图覆盖项 |
| 主挂件与设置 | 无框透明挂件、独立设置窗、分组快捷菜单和托盘入口 | 右击卡片及间距，切换 GLM 和图表，检查子菜单沿屏幕边缘定位、滚动区上方点击、Esc、点外关闭和焦点恢复。检查托盘提示、隐藏、恢复及退出 |
| 拖动、折叠和尺寸 | 卡片排序与移动窗口分开，额外明细独立折叠 | 在标题、图表和进度条拖动。排序时卡片跟手，松开后平滑归位。收展后按当前宽度适配高度，检查底部内容和可用高度的四分之三上限。验证锁定、八向缩放、跨屏和重启 |
| 余额 | 真实余额、灰色断档、可选回溯、绿虚线和耗尽标记 | 核对周期起点、回升、缺测、耗尽和重置。回溯开关只改绘制。GPUI 周窗口最早可在 4 小时后初估，满 24 小时恢复全天基线。5 小时窗口使用一小时外推，详见[预测与悬停](balance-forecast-interaction-plan.md) |
| 消耗 | 蓝色实测、每日实耗、对数轴、四档金线、上周 168 小时 | 对照跨午夜、断档、余额回升、短样本和上周区间。独立开关两张图和两条预测线，检查纵轴单位、提示和真实读数 |
| 日期和提醒 | 周轴分日、短窗口分时、当前游标、重置时间与券到期菱形 | 检查窄窗标签、首尾不完整日期、夏令时及跨时区。核对券数量和悬停明细，区分重置与券到期 |
| 外观和性能 | 透明窗口、系统字体、浮动或固定状态栏 | 在亮暗背景以及 100%、125%、150% 缩放下核对底壳、边线、文字裁剪和点击区域。同机比较首屏、空闲 CPU/GPU、工作集、拖动慢帧和分发大小 |

## Windows 实现记录

[原生窗口层](../gpui-desktop/src/windows_shell.rs)负责窗口拖动、托盘、置顶及系统边框。锁定版本的 GPUI 在 Windows 上需要原生拖动入口，主挂件用 Win32 标题栏拖动消息交接。排序、按钮点击和窗口移动要分别判断，避免点击触发拖动或松开后仍处于排序状态。

### 整窗矩形底盘：Windows 实测（2026-12-11）

主挂件已经请求透明 DirectComposition 表面，根布局也没有主动铺底，但 Windows 仍启用非客户区绘制。针对测试窗口调用 `DwmSetWindowAttribute(DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED)` 后，实机确认卡片外的矩形底盘消失；API 调用成功，重新启动后 `DWMWA_NCRENDERING_ENABLED` 读回为关闭。修复只在使用 DirectComposition 的主挂件窗口应用，保留卡片自身的背景和阴影，不改独立设置窗口。此证据证明本机的底盘可通过此设置消除，不证明所有 Windows 版本和显卡均相同。

非客户区绘制与透明渲染表面、卡片阴影是不同层，不能把整窗底盘误当作卡片绘制。禁用系统非客户区绘制后，仍须逐项验证八向缩放、标题区及曲线拖动、右键、焦点、DPI 和跨屏；不以底盘消失推断这些交互已通过。参考 [Microsoft DWM 非客户区绘制说明](https://learn.microsoft.com/en-us/windows/win32/dwm/composition-ovw#controlling-non-client-region-rendering)。

### 字体和曲线

透明窗口下 DirectWrite 使用灰度抗锯齿。保留系统字体，先核对字重、字号、设备缩放与截图倍率。曲线、命中和时间标签使用同一横轴，日期碰撞按排版后的宽度检查。菜单与控件独立于曲线绘制。鼠标移动只应改变提示和定位，优化历史路径前先测量。

## 源码和历史记录

- Electron 的[窗口与菜单](../desktop/main.cjs)、[手势与图表](../desktop/renderer.js)、[采样和预测](../desktop/quota-history.cjs)、[样式](../desktop/quota.css)。
- GPUI 的[挂件](../gpui-desktop/src/native.rs)、[设置](../gpui-desktop/src/native/settings.rs)、[绘制](../gpui-desktop/src/chart_view.rs)、[时间轴和余额外推](../gpui-desktop/src/chart_parity.rs)。
- [2026-12-10 至 12-11 的迁移审计与截图差异记录](https://github.com/jingkewsword/quota-deck/blob/d30b047c2906c5dfbfdd9cb5c9a47a922e7bd58b/docs/quota-deck-gpui-parity.md)保留了当时的分支状态和原始验收项。
