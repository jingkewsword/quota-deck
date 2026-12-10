# Quota Deck GPUI：原版功能对照与验收

这是迁移清单，不是已实现清单。原版基准：Moyf/quota-deck v0.2.2（`2d35bcdf`）；本次核对：[GPUI #2 `f1550a73`](https://github.com/jingkewsword/quota-deck/blob/f1550a73b7466fbc4570070683e271ed04d9b45c/gpui-desktop/src/native.rs)、[四档预测 #3 `b5b2e906`](https://github.com/jingkewsword/quota-deck/blob/b5b2e9061c1945e4211af7f717db14da898f7329/gpui-desktop/src/native.rs)。Win11 并排截图左为 GPUI、右为原版。内容不包含个人账号、真实额度历史或截图。原版在清空设置后默认关闭两张图；截图是两图已打开状态，对照验收必须使用相同设置和数据。

## 分层原则

- #2 是能够独立替代原版桌面显示的基线：原版两张图、快捷菜单和交互均应由这一层提供。#3 继承 #2，只把**消耗图**的推荐/预测扩展为四档；保留绿色余额预测的独立开关，不改变凭据、历史格式和采样账户边界。
- **功能等效，做法可以改进。** 不要求沿用 Electron 的组件、实现细节或逐像素复刻。有更顺手、更轻量或更稳的做法就用，只要场景、信息和控制能力不缩水，现有使用方式也不变难。视觉默认跟随原版已经成立的层级、配色、间距和图表表达；有明确收益的视觉改进可以保留，验收时说明它改善了什么。
- 保留**主挂件右键快捷设置**，不是只有托盘右键；独立 GPUI 设置窗口是增量改进，两处操作同一份设置、立即同步、重开保持。主挂件外层常态完全透明；卡片可调不透明不等于窗口可以多一层蒙版。设置独立窗口可以有自己的底色。
- 窗口和打包 CI 通过只是构建与启动证据，不代表原版功能齐全或实机视觉等价。文档所列待实现项不因这次提交关闭。

## 截图直接暴露的问题

1. GPUI 左侧卡片外仍有带描边/投影的整块浅色矩形，原版右侧只有卡片和底部状态条。现有代码已经设透明窗口且挂件根未主动设背景；不能从截图断言来源是 DWM、GPUI 合成、窗口客户区或控件。用 Win11 锁定/解锁、聚焦/失焦、鼠标进出与多个 DPI 的同案截图定位。
2. 左侧周轴首日太窄，日期标签与相邻日期或下方倒计时碰撞。原版还给短窗明确的起止日期/时刻；高亮“今天”、标记“当前时刻”、右侧“本窗口重置时刻”是不同信息。不要把首/末日强行等分。
3. 左侧实测历史是细折线，右侧还有轴线、区间面积、当前点竖线、断点表达和近点读数。两图有金色参考线；本次截图没有足够证据判断绿色预测是否应该显示，按连续 24 小时趋势和数据新鲜度验证。
4. 左侧只显示「重置额度 2」。右侧的「下次重置 2 天后」「共 2 张可用」、周期内菱形以及到期详情是不同层级。该「下次重置」是**最近一张券到期提示**，不是配额窗口重置时间；本产品也不兑换券。

## 逐项状态矩阵（Astra 审计，主线程按源代码复核）

「已接」只说明代码存在，不代表实机验收通过。每项都要按同一输入与原版行为对照。当前分支定位：[ #2 图表/设置与渲染 ](https://github.com/jingkewsword/quota-deck/blob/f1550a73b7466fbc4570070683e271ed04d9b45c/gpui-desktop/src/native.rs#L319-L806) · [ #3 图表/设置与渲染 ](https://github.com/jingkewsword/quota-deck/blob/b5b2e9061c1945e4211af7f717db14da898f7329/gpui-desktop/src/native.rs#L426-L1019)。

| 特性 | #2 当前 | #3 相对 #2 / 验收 | 原版证据 |
|---|---|---|---|
| 透明桌面挂件 | 透明窗口、浮动卡片及状态条已接；实机仍能看到整窗浅色矩形，未通过视觉验收 | 同；只允许解锁悬停或操作时出现轻边界提示，不出现空白蒙版 | [原版窗口](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/main.cjs#L2590-L2605) / [原版 CSS](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/quota.css#L68-L123) |
| 挂件右键与键盘快捷菜单 | 独立设置窗有；主挂件右键、Shift+F10 未接。托盘右键只有显示/刷新/退出 | 同；设置窗新增消耗预测四档，不能替代快捷菜单 | [菜单](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/main.cjs#L869-L1025) / [快捷键](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L742-L765) |
| 供应商可见性 | Codex、GLM 固定显示，无单独开关；已有授权的扩展卡可显示 | 同；需按原版保留至少一家，区分隐藏与停用 | [可见性](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/preferences.cjs#L35-L50) / [菜单](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/main.cjs#L843-L911) |
| 卡片标题与管理 | 静态标题；缺原版全名/套餐徽章、展开/收起摘要、拖拽排序和持久化 | 同 | [卡片结构](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L548-L565) / [拖拽与渲染](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L610-L692) |
| 额度含义与色阶 | Codex 用已用；GLM/自定义显示剩余且阈值不同 | 同；所有额度条按原版用已用，75%/90% 色阶统一；余额图仍显示剩余 | [色阶](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/quota-format.js#L5-L8) / [额度条](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L317-L349) |
| 日期分段与今日 | 周窗口按本地日切分已接；缺可关闭、短首末标签处理，实机挤字 | 同；今日所在日期高亮 ≠ 精确当前时刻标线 | [日期逻辑](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/quota-format.js#L46-L64) / [标签规则](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/quota.css#L428-L453) |
| 周期头尾、当前时刻与重置时间 | 周有倒计时和绝对结束；5h 只在标题倒计时，无图起止/绝对结束。轨有时间底层，但缺原来可区分的当前线和图内新鲜样本标记 | 同；参考层与实用量应彼此可见，刻度沿同一时轴 | [周期与日期](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L302-L424) / [当前时刻样式](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/quota.css#L351-L375) |
| 重置券 | 只画券总数；缺最近到期、已知/未知日期明细、限定在周期内的菱形和提示 | 同；旧券过期、窗外、未知不得错画；不兑换券 | [时点筛选与未知值](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/quota-format.js#L67-L107) / [券摘要](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L507-L529) |
| 实测余额与消耗 | 有绿色额度折线；无原版蓝色消耗图。缺轴网、随段面积、孤点、灰桥/断口、真实重置注记、空态和悬停/聚焦值 | 新增蓝色实测消耗，但原版绘图语义尚未全部移植；关预测仍留历史，两个图可各自关闭 | [曲线与异常点](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L225-L314) / [绘图样式](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/quota.css#L337-L419) |
| 两类预测/推荐 | 条件式绿余额线及独立开关已接；无原版金色消耗推荐线及原历史节律切换 | 有金线及四档；缺原版两图各自高度/关闭、速率对数轴、预测提示。24 小时趋势可跨采样断档插值，不跨余额回升；资料旧时应隐藏绿线 | [两类指导线](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L103-L223) / [趋势选样](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/quota-history.cjs#L315-L326) |
| 主题、字号、图尺寸 | 有深/浅和 5 档不透明度；缺跟随系统、13/15/17px、两张图各自高/中/低/关。现总图默认开，与原版两图默认关不符 | 同；日分段默认开但需可关 | [默认值](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/preferences.cjs#L3-L96) / [图高](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/quota.css#L337-L345) |
| GLM 与自定义详情 | 基础额度和授权卡余额历史已接；GLM MCP 列表无展开/余量；扩展卡缺网站、详情折叠、独立按天/余额/消耗、恢复视图默认 | 同；四档只针对 Codex，不补自定义接口 | [额度和扩展](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L441-L546) / [自定义菜单](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/main.cjs#L899-L912) |
| 应用内凭据与连接诊断 | 已有系统保存部分能力在 Rust core；GPUI 未完整接入配置文件、填 Key、测试连接、授权/撤销和安全错误反馈 | 同；不复制到明文，不要求解密 Electron 旧 Key；不管理用户 .env | [配置与诊断](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/main.cjs#L899-L912) / [错误菜单](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/main.cjs#L1007-L1025) |
| 真实启动与错误/历史降级 | 默认演示要点连接；原版真实/演示分别启动。无凭据、拉取失败、同成员同工作区旧快照、仍可展示的历史不可混用或显示成正常实时数据 | 同；必须校验账户切换不串历史 | [原版卡片状态](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L427-L489) / [历史保密边界](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/README.md#L32-L44) |
| 刷新、页脚和手势 | 有固定 5 分钟、立即刷新、窗口锁与置顶/托盘；缺 1/5/10/30 档、下次刷新实时倒计时、托盘动态摘要/完整菜单；拖动区域及可见手柄需对照 | 同；预测每 60 秒重算不等于原版所有时间标记的本地更新 | [状态时间和手势](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L698-L800) / [刷新菜单](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/main.cjs#L869-L881) |
| 布局恢复与桌面行为 | 保存部分偏好，主窗启动固定居中；未验证原版位置/尺寸、多屏回退、恢复默认、二开唤回、任务栏/Explorer 重启处理及 Esc、焦点提示 | 新增预测偏好；可单独继承旧预测，不等价于完整继承原版布局 | [原版恢复](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/main.cjs#L2568-L2618) / [原版托盘](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/main.cjs#L2751-L2785) |

## 可复测的验收卡

- 无网络固定快照：同一 5h + 周窗口、同样的局部日、夏令时或非整点时区、两张券（一张窗口内；另一张无已知到期），逐层对照原版和 GPUI。测试成对设置、2 张图各自关开、预测开关、时间跨午夜及重置。写出数据与截图之外的通过条件。
- 统一坐标：5h 两端时间、周各日期和今天、5h 与周当前时间标线、绿色耗尽菱形与白色券到期菱形各自定位。首尾局部日、短截面、缩放窗口后不得重叠或漏绘。
- 绘图用足量、新鲜和断档三套采样。确认绿线从当前画至耗尽或重置（只在条件满足时显示），金线保留原版推荐与预测区分；预测不回填历史。历史单点、无点、断档、余额回升和旧采样分别验，颜色不能代替事件或时间含义。
- Win11 跑相同快照，把卡片以外区域（包含卡间空隙和 footer 以上留白）与桌面底图对比。锁定时没有外框/底板；原版的边界提示只在解锁悬停或拖动出现。实机验证 100% 与 150% DPI、窗口跨屏、设置开/关/复开、置顶解除后二窗口行为、托盘真实点击和 Explorer 重启。不能把 CI 打开一个独立窗口当作这些都验过。
- 主挂件右键切换 GLM/Codex/扩展卡，保留至少一张有效卡；与设置窗口的开关相互反映，重启仍保留；不用真的发送 API 请求。额外 provider 的可见性语义与 GLM/Codex 分开，按原版诊断测试。

## 开工顺序

1. **P0 验收阻塞**：透明外层与右键快捷设置；内容密度、日期防碰撞、窗口头尾/今天/当前时刻、券到期和详情；独立控制两张图、余额与速率绘图（#2），#3 的四档只覆盖消耗指导线。
2. **P1 替代阻塞**：逐个补其他原有显示和行为，尤其卡片标题/套餐/展开与排序、系统主题与字号、刷新选择、窗口位置/尺寸恢复、额外供应商动作和诊断。每组补固定快照或交互回归，不依赖用户私有凭据。
3. **收尾**：逐项以「已完整验证 / 部分 / 未迁移 / 本次刻意不同」结案；保留轻量 GPUI，任何实机差异在验证前保持打开，不以包体或成功出包代替验收。

## 原版源码索引

- [窗口建立](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/main.cjs#L2586-L2618)、[透明外层与卡片](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/quota.css#L68-L116)、[主挂件右键与窗口手势](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L721-L803)。
- [原版主菜单（刷新、卡片、供应商、外观、图表和窗口）](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/main.cjs#L869-L1016)、[持久首选项、默认值和可见性回退](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/preferences.cjs#L3-L96)。
- [图表生成、断点、悬停和坐标](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L103-L314)、[周轴、实际使用/已流逝、券标记和倒计时](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L317-L424)、[卡片、券摘要和扩展明细](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L468-L565)、[刷新状态和本地时钟](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L698-L719)。

## 先修语义，再对齐外观

- **同一百分数必须同义。** 原版 [所有额度条](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/desktop/renderer.js#L317-L337) 统一用已用百分比，图中的余额另用剩余。GPUI #3 [通用 meter 与 Codex 分支](https://github.com/jingkewsword/quota-deck/blob/b5b2e9061c1945e4211af7f717db14da898f7329/gpui-desktop/src/native.rs#L384-L463) 将 Codex 改回已用，但 [GLM 与自定义卡仍走剩余条](https://github.com/jingkewsword/quota-deck/blob/b5b2e9061c1945e4211af7f717db14da898f7329/gpui-desktop/src/native.rs#L896-L939)。样例：用掉 20%，原版额度条是 20%，不是 80%；余额曲线仍应是剩余 80%。色阶与满额同样应对齐，不刷错数据。
- **券数据已取到，显示没有接上。** [Rust providers](https://github.com/jingkewsword/quota-deck/blob/b5b2e9061c1945e4211af7f717db14da898f7329/rust-desktop/src/providers.rs#L166-L177) 取 `creditExpiries`，[解析](https://github.com/jingkewsword/quota-deck/blob/b5b2e9061c1945e4211af7f717db14da898f7329/rust-desktop/src/lib.rs#L80-L91) 可能保留 ISO 字符串或归一数值。显示层按 ISO、秒、毫秒以及未知值测试；不应只认一种再捏造到期时刻。最近券到期、总数、未知数量、同窗内按规则去重的标记都独立验证。
- 内置供应商的“隐藏”仅影响显示，不等于停止查询；自定义配置 `visible:false` 在原版会停止查询。独立设置和右键都不能把“隐藏”和“停用”混为一谈。[原版说明](https://github.com/Moyf/quota-deck/blob/2d35bcdf3ac4a692054ad2d6d9b79001e13bba24/README.md#L28-L38)
- 记录流程差异：当前 GPUI 标准启动先用演示数据，连接后才开始固定 5 分钟刷新；原版标准启动用真实数据，演示是专门入口。GLM 时长已在 [Rust 输出](https://github.com/jingkewsword/quota-deck/blob/b5b2e9061c1945e4211af7f717db14da898f7329/rust-desktop/src/lib.rs#L63-L77)，GPUI 卡片把它置空；连接失败/同账号旧快照降级也需独立验收，不修改现有凭据策略以掩盖差距。

## 替代 Electron 的放行条件

当前 #2、#3 **都是预览**。构建绿灯、安装包大小、渲染截图各不能单独证明等效。要求每条原版特性执行并记录「通过」「修复后复验」「未实机验证」，等效或更优的实现直接验收，不要求机械复刻；只有移除原有操作、改变数据含义或降低可用性等实质退化，才需明确确认，不能默认放行。独立设置窗口可作为改进，原版快捷入口仍保留。用同一个测试数据集、同一时钟／时区、同一组设置，对照 Electron 和 Rust+GPUI。对凭据，遵守用户已有决定：应用自己保存的 Key 用系统保护，不强求自动解密旧 Key，允许用户重新输入；不管理 `.env`。此差异不放行其它凭据或供应商功能缺失。

每条验收应记录：原版参考与触发条件、Rust 分支及精确提交、对照输入与期望、实际结果、验证方式（自动／真实 Win11）、证据链接。不得用某个 UI 已写、别的分支能做、或者 core 已有数据替代本分支验证。优先补不损害原版语义的夹具和自动断言，再做原版与新包并排验收。当前不在本文件内记个人目录、真实账户信息、授权或截图。

## 正式运行与测试数据

- 正常启动直接走已有登录/凭据与真实额度查询，只使用已经按成员和工作区归属的真实历史。首屏等待、未登录、缺 Key 或查询失败均如实提示；不显示示例数字、不自动填历史，也不回退到假数据。
- 合成数字仅在 CI、自测和 `--smoke-test` 内验证渲染及边界，不进入普通启动路径和真实历史。用户验收使用自己的实际历史；没有足够样本时保留空态，不要求用户导出、上传或改写记录。
- 这一条只收敛启动路径；启动仍须验证真实登录与缺凭据、同账号保留历史和账号切换。上表是原审核提交的历史快照，不代表此项仍未改，也不放行同账号旧快照降级等剩余功能。

## 本轮：主挂件交互

- 主挂件右键直接显示紧凑 GPUI 快捷菜单，不给挂件涂一层底色。菜单应能切换供应商显示、日期分段、余额趋势和余额预测、置顶和锁定，打开独立设置。#3 的蓝色实测消耗图独立显示，金色四档只控制消耗预测；绿色余额线沿用最近 24 小时平均外推。切换卡片显示不改变帐号、凭据或历史采集。
- 卡片标题独立控制 Codex、GLM 和各自定义供应商的折叠，折叠后保留标题和现有真实额度摘要。GLM 与自定义供应商的额外用量独立展开；这些交互状态重开应保持。
- 底壳修复只针对使用 DirectComposition 的挂件 HWND：保留卡片表面和原透明交换链，关闭叠加的系统与旧式色底；不改变独立设置窗。底壳是否真的消失须做桌面像素或实机核对。
- 验收：分别在展开的卡片和卡片间距上右键，选择隐藏 GLM 后重新打开菜单恢复；依次折叠 Codex、GLM 和一个自定义供应商，确认另一张卡的状态不变，额外用量独立，再退出重开确认设置。Win11 在彩色桌面上比较卡片间距和外沿像素；失去焦点、打开/关闭菜单、锁定/解锁均不应出现贯穿整个挂件的底板。保留卡片底色及独立设置窗的正常背景。
