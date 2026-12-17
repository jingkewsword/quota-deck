;(function (root, factory) {
  if (typeof module === 'object' && module.exports) module.exports = factory()
  else root.QuotaFormat = factory()
})(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  // 与 dual-quota.py 一致的颜色阈值：>=90 红，>=75 黄，其余绿。
  function levelForUsed(used) {
    return used >= 90 ? 'red' : used >= 75 ? 'yellow' : 'green'
  }

  function pad2(value) {
    return String(value).padStart(2, '0')
  }

  function formatCountdown(msRemaining) {
    if (!Number.isFinite(msRemaining) || msRemaining <= 0) return '即将重置'
    const totalMinutes = Math.floor(msRemaining / 60000)
    const days = Math.floor(totalMinutes / 1440)
    const hours = Math.floor((totalMinutes % 1440) / 60)
    const minutes = totalMinutes % 60
    if (days) return `${days}天${pad2(hours)}小时${pad2(minutes)}分`
    return `${hours}小时${pad2(minutes)}分`
  }

  // 本机时区显示 MM-DD HH:mm；倒计时是相对时长，不受时区影响。
  function formatDateTime(epochMs) {
    if (!Number.isFinite(epochMs)) return ''
    const date = new Date(epochMs)
    return `${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}`
  }

  function formatClock(epochMs) {
    if (!Number.isFinite(epochMs)) return '—'
    const date = new Date(epochMs)
    return `${pad2(date.getHours())}:${pad2(date.getMinutes())}`
  }

  const HOUR_MS = 3600 * 1000
  const DAY_MS = 24 * HOUR_MS

  // 本机时区 MM-DD，用于按天分块的日期标签。
  function formatMonthDay(epochMs) {
    const date = new Date(epochMs)
    return `${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`
  }

  // 按本地自然日切分周期：块边界是本地零点，首尾两天可能不满 24h。
  // 例：周期从 11-25 15:42 到 12-02 15:42 → 11-25(8.3h)、11-26…12-01（各 24h）、12-02(15.7h)。
  // 返回 [{ label, start, end }]；超过 maxDays 块时返回空，避免超长窗口逐天铺开。
  function daySegments(resetAt, periodMs, maxDays = 16) {
    if (!Number.isFinite(resetAt) || !Number.isFinite(periodMs) || periodMs <= 0) return []
    const startMs = resetAt - periodMs
    const segments = []
    let midnight = new Date(startMs)
    midnight.setHours(0, 0, 0, 0)
    let cursor = startMs
    while (cursor < resetAt) {
      midnight = new Date(midnight)
      midnight.setDate(midnight.getDate() + 1)
      const end = Math.min(midnight.getTime(), resetAt)
      segments.push({ label: formatMonthDay(cursor), start: cursor, end })
      cursor = end
    }
    return segments.length > maxDays ? [] : segments
  }

  function dailyUsage(balance, start, end) {
    const days = daySegments(end, end - start).map(day => ({ ...day, used: 0, observedMs: 0, observedEnd: null }))
    let index = 0
    for (const run of balance) {
      for (let i = 1; i < run.length; i++) {
        const [from, before] = run[i - 1]
        const [to, after] = run[i]
        let t = from
        while (t < to && index < days.length) {
          const day = days[index]
          if (t >= day.end) { index++; continue }
          const until = Math.min(to, day.end)
          day.used += (before - after) * (until - t) / (to - from)
          day.observedMs += until - t
          day.observedEnd = until
          t = until
        }
      }
    }
    return days.filter(day => day.observedMs > 0)
      .map(day => ({ ...day, rate: day.used * HOUR_MS / day.observedMs }))
  }

  // 重置券摘要左侧文案：最近一张可用券距到期还有多久。
  function creditExpiryLabel(expiries = [], now) {
    const current = Number.isFinite(now) ? now : Date.now()
    const next = Math.min(...expiries.filter(Number.isFinite))
    if (!Number.isFinite(next)) return '下一张重置券到期：时间未知'
    const left = next - current
    if (left <= 0) return '下一张重置券即将到期'
    if (left >= DAY_MS) return `下一张重置券到期：${Math.floor(left / DAY_MS)} 天后`
    return left >= HOUR_MS ? `下一张重置券到期：${Math.floor(left / HOUR_MS)} 小时后` : '下一张重置券到期：1 小时内'
  }

  // 到期时间按 [起点, 终点) 归属周期。当前周期每 24 小时保留最早一张，未来周期展示各到期时刻。
  // percent 是到期时刻在周期中的位置，用来把标记画到进度条上。
  function inPeriodResets(expiries, resetAt, periodMs, now) {
    const current = Number.isFinite(now) ? now : Date.now()
    if (!Number.isFinite(resetAt) || !Number.isFinite(periodMs) || periodMs <= 0) return []
    const start = resetAt - periodMs
    const seen = new Set()
    const result = []
    for (const expiry of (expiries || []).filter(Number.isFinite).sort((a, b) => a - b)) {
      if (expiry <= current || expiry < start || expiry >= resetAt) continue
      const key = start > current ? expiry : Math.floor((expiry - start) / DAY_MS)
      if (seen.has(key)) continue
      seen.add(key)
      result.push({ percent: ((expiry - start) / periodMs) * 100, at: expiry })
    }
    return result
  }

  function creditExpiryTooltip(count, expiries = []) {
    const groups = new Map()
    let known = 0
    for (const expiry of expiries.filter(Number.isFinite).sort((a, b) => a - b).slice(0, count)) {
      const date = new Date(expiry)
      const label = `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`
      groups.set(label, (groups.get(label) || 0) + 1)
      known++
    }
    const lines = [...groups].map(([date, total]) => `${date} · ${total} 张`)
    if (!known) return '到期日期未知'
    if (known < count) lines.push(`${count - known} 张到期日期未知`)
    return `重置券到期日期\n${lines.join('\n')}`
  }

  function formatRefreshIn(msRemaining) {
    if (!Number.isFinite(msRemaining) || msRemaining <= 0) return '即将刷新'
    const minutes = Math.round(msRemaining / 60000)
    return minutes >= 1 ? `${minutes} 分钟后刷新` : '1 分钟内刷新'
  }

  // 时间进度：按窗口已流逝时间比例推算的「预期用量」。
  // 例：5h 窗口走到第 3 小时 → 60%。用于对比实际用量是快是慢。
  function expectedPercent(resetAt, periodMs, now) {
    const current = Number.isFinite(now) ? now : Date.now()
    if (!Number.isFinite(resetAt) || !Number.isFinite(periodMs) || periodMs <= 0) return null
    const elapsed = periodMs - (resetAt - current)
    return Math.min(100, Math.max(0, (elapsed / periodMs) * 100))
  }

  // 信用额度类数字：整数原样，小数保留最多两位。
  function formatNumber(value) {
    const numeric = Number(value)
    if (!Number.isFinite(numeric)) return '—'
    if (Number.isInteger(numeric)) return String(numeric)
    return String(Math.round(numeric * 100) / 100)
  }

  // 一个连续段一条路径。相邻斜率异号时切线为零；同号时限于较小斜率，
  // 使每段贝塞尔的控制点都位于两个观测值之间。
  function smoothChartPath(points) {
    if (!points.length) return ''
    const pair = (x, y) => x.toFixed(3) + ' ' + y.toFixed(3)
    const commands = ['M' + pair(...points[0])]
    const slopes = []
    for (let i = 1; i < points.length; i++) {
      const [x, y] = points[i]
      const [prevX, prevY] = points[i - 1]
      slopes.push((y - prevY) / (x - prevX))
    }
    function tangent(i) {
      if (i === 0) return slopes[0]
      if (i === slopes.length) return slopes[i - 1]
      const a = slopes[i - 1]
      const b = slopes[i]
      return Math.sign(a) === Math.sign(b) ? Math.sign(a) * Math.min(Math.abs(a), Math.abs(b)) : 0
    }
    for (let i = 1; i < points.length; i++) {
      const [x0, y0] = points[i - 1]
      const [x1, y1] = points[i]
      const dx = (x1 - x0) / 3
      commands.push('C' + pair(x0 + dx, y0 + dx * tangent(i - 1)),
        pair(x1 - dx, y1 - dx * tangent(i)), pair(x1, y1))
    }
    return commands.join(' ')
  }

  // 曲线保存在各时间格的中心点，按目标时刻的本地时间跨午夜插值。
  function rateAtHour(profile, hour) {
    const ms = hour * HOUR_MS
    const local = ms - new Date(ms).getTimezoneOffset() * 60000
    const position = ((local % DAY_MS + DAY_MS) % DAY_MS) / DAY_MS * profile.length - 0.5
    const left = Math.floor(position)
    const index = (left + profile.length) % profile.length
    const next = (index + 1) % profile.length
    return profile[index] + (profile[next] - profile[index]) * (position - left)
  }

  // 曲线按折线绘制，用同一组端点的梯形积分精确分配剩余额度。
  function predictedRates(profile, now, end, remaining) {
    if (!(end > now) || !Number.isFinite(remaining) || remaining < 0) return []
    const flat = remaining * 3600000 / (end - now)
    if (!profile || !remaining) return [[now, flat], [end, flat]]
    const segments = Math.ceil((end - now) / (15 * 60000))
    const points = []
    let integral = 0
    for (let i = 0; i <= segments; i++) {
      const t = now + (end - now) * i / segments
      const v = Math.max(0, rateAtHour(profile, t / HOUR_MS))
      if (i) integral += (points[i - 1][1] + v) / 2 * (t - points[i - 1][0]) / 3600000
      points.push([t, v])
    }
    if (!integral) return [[now, flat], [end, flat]]
    return points.map(([t, v]) => [t, v * remaining / integral])
  }

  function isGlmKeyError(error) {
    return /请在右键菜单配置 API Key|GLM API Key|认证失败/.test(error || '')
  }

  return {
    rateAtHour,
    predictedRates,
    smoothChartPath,
    isGlmKeyError,
    levelForUsed,
    formatCountdown,
    formatDateTime,
    formatClock,
    creditExpiryTooltip,
    formatMonthDay,
    daySegments,
    dailyUsage,
    creditExpiryLabel,
    inPeriodResets,
    DAY_MS,
    formatRefreshIn,
    expectedPercent,
    formatNumber
  }
})
