# Quota Deck forecast

Pure Rust consumption guidance shared by host applications. The caller supplies
already account-scoped samples, the current quota windows and time. The library
computes balance, depletion, backfill, recommended rates and the four-mode guide.
It never writes inferred points into observations. Call `calculate_in` with an explicit
timezone when reproducing results; `calculate` uses the host's local timezone.
All desktop hosts can call the same API without a JavaScript runtime.


## 四档消耗指导

- 关闭。仅隐藏金线。
- 均分预测。按本地日期从历史主峰学习每天一个余弦峰，峰宽由消耗分散度决定。保留当前峰的下降段，过完峰段再按剩余峰数重分。没有可用峰时均摊至重置。
- 高级预测。沿用 [Hane 的实现](https://github.com/Moyf/quota-deck/pull/14) 和上游 v0.3.0 的累计 24 小时有效观测要求。默认回看 14 天、半衰期 3 天、5 分钟本地时段、90 分钟环形高斯平滑。历史不足时均摊。
- 自适应预测。按覆盖时长与日期数融合统一曲线及工作日、周末曲线，结合最近一小时速率并随预测距离衰减。默认将最后 60 分钟设置为加速时段。临近截止时，剩余额度中分给末段三次曲线的比例增大，不按历史峰值封顶。

自适应模式默认将当前 Codex 周期内最近一张可用券的到期时间作为周额度提前消耗目标。可以关闭。五小时窗口始终按自身重置计算。金线止于目标，真实重置时间不变，不兑换、不虚构新的额度。额度仍有剩余且券过期时，下次计算重新选目标。金线面积等于剩余额度，所有预测均不写回历史。

旧 simple 转为高级，旧 complex 转为自适应。新安装默认高级。
