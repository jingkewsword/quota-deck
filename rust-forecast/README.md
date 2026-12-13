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
- 高级预测。沿用 [Hane 的分时拟合](https://github.com/Moyf/quota-deck/pull/14) 和 [#18 的短历史规则](https://github.com/Moyf/quota-deck/pull/18)。只要有效区间有消耗就可以拟合，排除断采、回升及重置区间。仅有一段等速消耗时曲线仍为水平线，没有有效消耗时均摊。默认回看 14 天、半衰期 3 天、5 分钟本地时段、90 分钟环形高斯平滑。
- 自适应预测。沿用高级预测的分时拟合和相同的平滑宽度。只观测一天也保留连续采样中的低谷，断采、短窗口受限或额度已耗尽的时段不作为休息证据。工作日和周末各有多个观测日期后，按各组覆盖情况逐渐分开拟合。最近一小时的实测速率只影响近期，权重随预测距离衰减。每次刷新以剩余额度除以剩余小时数，得到整段所需均速。默认周窗口剩 8 小时起逐步淡化历史尖峰，最后 1 小时完全过渡到两侧对称的宽顶形状。短窗口默认从剩余半个周期开始过渡。临期权重仅由刷新时刻决定，不随图上采样点向右增加。相同余额下时间越短，整段均速越高。若消耗跟上进度，均速可以持平或下降。

自适应模式默认将当前 Codex 周期内最近一张可用券的到期时间作为周额度提前消耗目标。可以关闭。五小时窗口始终按自身重置计算。金线止于目标，真实重置时间不变，不兑换、不虚构新的额度。额度仍有剩余且券过期时，下次计算重新选目标。金线面积等于剩余额度，所有预测均不写回历史。

旧 simple 转为高级，旧 complex 转为自适应。新安装默认高级。
