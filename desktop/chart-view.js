'use strict'

// Only the visible range changes. The reset time and samples still belong to the full cycle.
;(function (root, factory) {
  if (typeof module === 'object' && module.exports) module.exports = factory(require('./quota-format.js'))
  else root.QuotaCharts = factory(root.QuotaFormat)
})(globalThis, function (format) {
  const hour = 3600000, week = 168 * hour
  const scales = new Map()

  function credit(win, options, now) {
    if (!options.codex || !(options.credits > 0) || win.periodMs !== week ||
        !(now >= win.resetAt - week && now < win.resetAt)) return null
    return format.inPeriodResets(options.creditExpiries, win.resetAt, week, now)[0]?.at ?? null
  }

  function clipGuide(points, end) {
    const index = points.findIndex(p => p[0] > end)
    if (index < 0) return points
    if (index === 0) return []
    const shown = points.slice(0, index)
    const [a, y] = shown.at(-1), [b, z] = points[index]
    if (a < end) shown.push([end, y + (z - y) * (end - a) / (b - a)])
    return shown
  }

  function axis(series, peak) {
    const key = JSON.stringify([series.owner,series.id,series.start,series.end])
    const old = scales.get(key)
    if (old >= peak && peak >= old * 0.6) return old
    const unit = 10 ** Math.floor(Math.log10(Math.max(1,peak)))
    const next = [1,1.5,2,3,4,5,6,8,10].map(n=>Math.ceil(n*unit)).find(n=>n>=peak) ?? Math.ceil(peak)
    if (scales.size >= 128 && !scales.has(key)) scales.delete(scales.keys().next().value)
    scales.set(key, next)
    return next
  }

  function ticks(end, period, short) {
    if (!Number.isFinite(end) || !(period > 0)) return []
    if (!short || period > 36 * hour) return format.daySegments(end, period)
    const step = [5,10,15,30,60,120,180,240,360].map(n=>n*60000).find(n=>n*8>=period)
    const result = []
    for (let at = end - period; at < end;) {
      // Advance in real time, preserving two distinct repeated local hours at DST fall-back.
      const local = at - new Date(at).getTimezoneOffset() * 60000
      const next = Math.min(end, at + step - local % step)
      result.push({start:at, end:next, label:format.formatClock(at)})
      at = next
    }
    return result
  }

  // Clipping can shorten the last segment, so interpolate by timestamp.
  function guideRate(points, t) {
    const right = points.findIndex(p => p[0] > t)
    if (right < 0) return points.at(-1)[1]
    if (!right) return points[0][1]
    const [a, x] = points[right - 1], [b, y] = points[right]
    return x + (y - x) * (t - a) / (b - a)
  }

  return { credit, clipGuide, guideRate, axis, ticks }
})
