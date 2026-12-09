'use strict'

const fs = require('node:fs')
const { localHour, rateAtHour } = require('./quota-format.js')
const HOUR_MS = 3600000
const WEEK_MS = 168 * HOUR_MS
const HISTORY_MS = 4 * WEEK_MS
const MAX_INTERVAL_MS = HOUR_MS
const BIN_MS = HOUR_MS / 4
// 样本只保留两个固定 ID 和五个数值；256 字节为每条对象及数组槽位的保守预算。
const SAMPLE_BUDGET_BYTES = 256
const MAX_RETAINED_SAMPLE_BYTES = 32 * 1024 * 1024
const MAX_SAMPLES = 2 * 28 * 24 * 60 * 4
const MAX_RETAINED_SAMPLES = Math.min(MAX_SAMPLES, Math.floor(MAX_RETAINED_SAMPLE_BYTES / SAMPLE_BUDGET_BYTES))
const MAX_LINE_LENGTH = 1024 * 1024
const MAX_HISTORY_READ_BYTES = 64 * 1024 * 1024
const WINDOW_TOLERANCE_MS = 1000

function inSampleWindow(t, resetAt, periodMs) {
  return Number.isSafeInteger(t) && Number.isFinite(resetAt) && Number.isFinite(periodMs) &&
    periodMs > 0 && periodMs <= WEEK_MS &&
    t >= resetAt - periodMs - WINDOW_TOLERANCE_MS && t <= resetAt + WINDOW_TOLERANCE_MS
}

function limitSamples(samples) {
  return samples.length > MAX_RETAINED_SAMPLES ? samples.slice(-MAX_RETAINED_SAMPLES) : samples
}

function samplesFrom(record) {
  if (record?.provider !== 'codex' || !Number.isSafeInteger(record.timestampMs)) return []
  const windows = record.data?.windows
  if (!Array.isArray(windows)) return []
  // 早期历史按五分钟采样，当时尚未保存每条记录的采样间隔。
  const interval = record.sampleIntervalMs ?? 300000
  if (!Number.isSafeInteger(interval) || interval <= 0 || interval > MAX_INTERVAL_MS) return []
  const result = []
  const rawPlan = record.data?.planType
  const planType = typeof rawPlan === 'string' && /^[a-z0-9_-]{1,32}$/i.test(rawPlan) ? rawPlan : null
  const shortCapped = windows.some(w => w?.periodMs === 5 * HOUR_MS && w.usedPercent === 100)
  for (const w of windows) {
    const id = w?.id === 'primary_window' ? 'primary_window'
      : w?.id === 'secondary_window' ? 'secondary_window' : null
    if (!id || result.some(sample => sample.id === id) ||
        !Number.isFinite(w.usedPercent) || w.usedPercent < 0 || w.usedPercent > 100 ||
        !inSampleWindow(record.timestampMs, w.resetAt, w.periodMs)) continue
    result.push({
      id, resetAt: w.resetAt, periodMs: w.periodMs,
      t: record.timestampMs, x: 100 - w.usedPercent, interval,
      ...(planType ? { planType } : {}),
      ...(shortCapped && w.periodMs === WEEK_MS ? { shortCapped: true } : {})
    })
    if (result.length === 2) break
  }
  return result
}

async function loadSamples(file, since, until = Date.now(), scope) {
  const flags = fs.constants.O_RDONLY | (fs.constants.O_NONBLOCK || 0)
  const handle = await fs.promises.open(file, flags)
  try {
    const stat = await handle.stat()
    if (!stat.isFile() || !Number.isSafeInteger(stat.size) || stat.size < 0)
      throw new Error('历史文件无效')
    if (stat.size === 0) return []
    const start = Math.max(0, stat.size - MAX_HISTORY_READ_BYTES)
    let skipLeadingLine = false
    if (start > 0) {
      const previous = Buffer.allocUnsafe(1)
      const { bytesRead } = await handle.read(previous, 0, 1, start - 1)
      skipLeadingLine = bytesRead !== 1 || previous[0] !== 10
    }
    // end 固定在已打开文件的快照上，追加或替换不会使本次读取无限增长。
    const stream = handle.createReadStream({ encoding: 'utf8', start, end: stat.size - 1, autoClose: false })
    const samples = []
    let next = 0
    let line = ''
    let oversized = false
    const cutoff = Math.max(since, until - HISTORY_MS)
    function acceptLine() {
      if (oversized) return
      let record
      try { record = JSON.parse(line) } catch { return }
      if (record?.timestampMs < cutoff || record?.timestampMs > until ||
          (scope !== undefined && record?.historyScope !== scope)) return
      for (const sample of samplesFrom(record)) {
        if (samples.length < MAX_RETAINED_SAMPLES) samples.push(sample)
        else {
          samples[next] = sample
          next = (next + 1) % MAX_RETAINED_SAMPLES
        }
      }
    }
    for await (const chunk of stream) {
      let from = 0
      if (skipLeadingLine) {
        const newline = chunk.indexOf('\n')
        if (newline < 0) continue
        skipLeadingLine = false
        from = newline + 1
      }
      while (from < chunk.length) {
        const newline = chunk.indexOf('\n', from)
        const end = newline < 0 ? chunk.length : newline
        if (!oversized) {
          if (line.length + end - from > MAX_LINE_LENGTH) oversized = true
          else line += chunk.slice(from, end)
        }
        if (newline < 0) break
        acceptLine()
        line = ''
        oversized = false
        from = newline + 1
      }
    }
    if (line || oversized) acceptLine()
    return samples.sort((a, b) => a.t - b.t)
  } finally {
    await handle.close()
  }
}

// 在连续段内按时间插值，窗口右端使用已知的最新采样。
function hourlyRates(run) {
  const halfHour = HOUR_MS / 2
  if (run.length < 2) return []
  // 两端的查询时间各自递增，沿采样向前移动即可。
  const interpolate = () => {
    let i = 1
    return time => {
      while (i < run.length - 1 && run[i][0] < time) i++
      const [t0, x0] = run[i - 1]
      const [t1, x1] = run[i]
      return x0 + (x1 - x0) * (time - t0) / (t1 - t0)
    }
  }
  const valueFrom = interpolate()
  const valueTo = interpolate()
  const rates = []
  for (const [time] of run) {
    const from = time - halfHour
    if (from < run[0][0]) continue
    const to = Math.min(time + halfHour, run.at(-1)[0])
    rates.push([time, (valueFrom(from) - valueTo(to)) * HOUR_MS / (to - from)])
  }
  // 20 分钟居中时间加权平滑，边缘只使用已有的速率。
  let firstSegment = 1
  return rates.map(([time, value]) => {
    const from = Math.max(time - 10 * 60000, rates[0][0])
    const to = Math.min(time + 10 * 60000, rates.at(-1)[0])
    if (from === to) return [time, value]
    let area = 0
    while (rates[firstSegment][0] <= from) firstSegment++
    for (let i = firstSegment; i < rates.length && rates[i - 1][0] < to; i++) {
      const [t0, v0] = rates[i - 1]
      const [t1, v1] = rates[i]
      const a = Math.max(t0, from)
      const b = Math.min(t1, to)
      const va = v0 + (v1 - v0) * (a - t0) / (t1 - t0)
      const vb = v0 + (v1 - v0) * (b - t0) / (t1 - t0)
      area += (va + vb) * (b - a) / 2
    }
    return [time, area / (to - from)]
  })
}
function forecastRate(run) {
  if (!run || run.length < 2) return null
  const [lastTime, lastBalance] = run.at(-1)
  const from = lastTime - 24 * HOUR_MS
  if (from < run[0][0]) return null
  let i = 1
  while (run[i][0] < from) i++
  const [t0, x0] = run[i - 1]
  const [t1, x1] = run[i]
  const beginning = x0 + (x1 - x0) * (from - t0) / (t1 - t0)
  return Math.max(0, (beginning - lastBalance) / 24)
}
// 分桶保留绝对时间以验证跨日周期；日内相位按每个时刻的本地时间计算。
function consumptionHours(samples, win, excludeCapped = false) {
  const bins = new Map()
  let previous
  for (const sample of samples) {
    if (sample.id !== win.id || sample.periodMs !== win.periodMs) continue
    if (!inSampleWindow(sample.t, sample.resetAt, sample.periodMs)) {
      previous = undefined
      continue
    }
    const prior = previous
    previous = sample
    if (!prior || (excludeCapped && (prior.x <= 0 || prior.shortCapped || sample.shortCapped))) continue
    const dt = sample.t - prior.t
    if (!Number.isSafeInteger(sample.t) || !Number.isSafeInteger(prior.t) ||
        !Number.isSafeInteger(sample.interval) || sample.interval <= 0 ||
        sample.interval > MAX_INTERVAL_MS || dt <= 0 || dt > sample.interval * 1.5 || sample.x > prior.x ||
        Math.abs(sample.resetAt - prior.resetAt) > 1000) continue
    for (let t = prior.t; t < sample.t;) {
      const index = Math.floor(t / BIN_MS)
      const end = Math.min(sample.t, (index + 1) * BIN_MS)
      const bin = bins.get(index) || { h: (index + 0.5) / 4, durationMs: 0, used: 0 }
      bin.durationMs += end - t
      bin.used += (prior.x - sample.x) * (end - t) / dt
      bins.set(index, bin)
      t = end
    }
  }
  return [...bins.values()].sort((a, b) => a.h - b.h)
}

function dailyFit(bins) {
  const durations = Array(24).fill(0)
  const used = Array(24).fill(0)
  for (const bin of bins) {
    const slot = ((Math.floor(localHour(bin.h)) % 24) + 24) % 24
    durations[slot] += bin.durationMs
    used[slot] += bin.used
  }
  const coverage = durations.reduce((a, b) => a + b, 0)
  if (coverage < 24 * HOUR_MS) return null
  const mean = used.reduce((a, b) => a + b, 0) * HOUR_MS / coverage
  if (!mean) return null
  const rates = used.map((v, h) => durations[h] ? v * HOUR_MS / durations[h] : mean)
  const terms = []
  for (let k = 1; k <= 3; k++) {
    let cos = 0
    let sin = 0
    for (let h = 0; h < 24; h++) {
      const phase = 2 * Math.PI * k * (h + 0.5) / 24
      cos += rates[h] * Math.cos(phase)
      sin += rates[h] * Math.sin(phase)
    }
    const weight = (1 - k / 4) / 12
    terms.push({ period: 24 / k, cos: cos * weight, sin: sin * weight })
  }
  return { base: rates.reduce((a, b) => a + b, 0) / 24, terms }
}

function residuals(bins, profile) {
  return bins.map(({ h, durationMs, used }) => ({
    h, durationMs, hours: durationMs / HOUR_MS,
    residual: used * HOUR_MS / durationMs - rateAtHour(profile, h)
  }))
}

// 对不等覆盖率的小时做加权正弦、余弦最小二乘。
function fitPeriod(rows, period) {
  let cc = 0, ss = 0, cs = 0, yc = 0, ys = 0
  for (const { h, hours, residual } of rows) {
    const angle = 2 * Math.PI * (h % period) / period
    const c = Math.cos(angle), s = Math.sin(angle)
    cc += hours * c * c
    ss += hours * s * s
    cs += hours * c * s
    yc += hours * residual * c
    ys += hours * residual * s
  }
  const det = cc * ss - cs * cs
  if (det <= 1e-9) return null
  return { period, cos: (ss * yc - cs * ys) / det, sin: (cc * ys - cs * yc) / det }
}

function consumptionProfile(samples, win) {
  const bins = consumptionHours(samples, win)
  const profile = dailyFit(bins)
  if (!profile) return null
  const start = bins[0].h
  const split = start + (bins.at(-1).h + 0.25 - start) * 2 / 3
  const training = bins.filter(b => b.h < split)
  const baseline = dailyFit(training)
  if (!baseline) return profile
  const train = residuals(training, baseline)
  const valid = residuals(bins.filter(b => b.h >= split), baseline)
  const trainMs = train.reduce((sum, b) => sum + b.durationMs, 0)
  const validMs = valid.reduce((sum, b) => sum + b.durationMs, 0)
  const baselineError = valid.reduce((sum, b) => sum + b.hours * b.residual ** 2, 0)
  let bestError = baselineError * 0.9
  let bestPeriod
  for (let period = 30; period <= 168 && period * 2 * HOUR_MS <= trainMs && period * HOUR_MS <= validMs; period += 6) {
    const term = fitPeriod(train, period)
    if (!term) continue
    const candidate = { base: 0, terms: [term] }
    const error = valid.reduce((sum, b) =>
      sum + b.hours * (b.residual - rateAtHour(candidate, b.h)) ** 2, 0)
    if (error < bestError) {
      bestError = error
      bestPeriod = period
    }
  }
  if (bestPeriod) {
    const term = fitPeriod(residuals(bins, profile), bestPeriod)
    if (term) profile.terms.push(term)
  }
  return profile
}

const PEAK_WIDTH = 2.5
function calendarDay(t) {
  const d = new Date(t)
  return Math.floor(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()) / (24 * HOUR_MS))
}
function isWeekend(day) {
  const weekday = new Date(day * 24 * HOUR_MS).getUTCDay()
  return weekday === 0 || weekday === 6
}
function circularDistance(left, right) {
  const diff = Math.abs(left - right)
  return Math.min(diff, 24 - diff)
}

// One template by default; accept a second peak only with repeated support.
function peakTemplate(days, complex) {
  const active = days.filter(d => d.used > 0)
  if (!active.length) return []
  const slots = Array(24).fill(0)
  for (const day of active) {
    for (let h = 0; h < 24; h++) slots[h] += day.slots[h] / day.used
  }
  const smoothed = slots.map((v, h) => 0.6 * v + 0.2 * (slots[(h + 23) % 24] + slots[(h + 1) % 24]))
  const ranked = smoothed.map((v, h) => [h, v]).sort((a, b) => b[1] - a[1])
  const [primary, score] = ranked[0]
  if (score < active.length / 12) return []
  // Center at the weighted time in the winning hour and its neighbors.
  const center = hour => {
    let offset = 0
    let mass = 0
    for (const d of active) {
      for (const { local, used } of d.parts) {
        const delta = (local - (hour + 0.5) + 36) % 24 - 12
        if (Math.abs(delta) <= 1.5) { offset += delta * used / d.used; mass += used / d.used }
      }
    }
    return ((hour + 0.5 + (mass ? offset / mass : 0)) + 24) % 24
  }
  const supports = h => active.filter(d => {
    const localShare = [23, 0, 1].reduce((sum, offset) => sum + d.slots[(h + offset) % 24], 0) / d.used
    return localShare >= 0.16
  }).length
  const secondary = complex && active.length >= 3 && supports(primary) >= 3
    ? ranked.find(([h, v]) => circularDistance(h, primary) >= 4 &&
      v >= score * 0.35 && supports(h) >= Math.max(3, Math.ceil(active.length / 2)))
    : null
  return secondary
    ? [{ hour: center(primary), weight: score }, { hour: center(secondary[0]), weight: secondary[1] }]
    : [{ hour: center(primary), weight: 1 }]
}

function calendarProfile(samples, win, { mode, planType }) {
  if (!['daily', 'complex'].includes(mode) || win.periodMs !== WEEK_MS || !Number.isFinite(win.resetAt)) return null
  const start = win.resetAt - WEEK_MS
  const lower = start - (mode === 'complex' ? WEEK_MS : 0)
  const currentPlan = typeof planType === 'string' && planType ? planType : null
  const endSample = samples.at(-1)?.t
  if (!Number.isFinite(endSample)) return null
  const usable = samples.filter(p => p.id === win.id && p.periodMs === WEEK_MS &&
    p.t >= lower && p.t <= win.resetAt &&
    (currentPlan ? p.planType === currentPlan : p.t >= start && !p.planType))
    .sort((a,b) => a.t - b.t)
  // Keep the observed time to distinguish unseen dates from genuine quiet dates.
  const bins = consumptionHours(usable, win, true)
  const byDay = new Map()
  const today = calendarDay(endSample)
  for (const { h, durationMs, used } of bins) {
    const t = h * HOUR_MS
    const id = calendarDay(t)
    if (id >= today) continue
    const day = byDay.get(id) || { id, slots: Array(24).fill(0), hours: 0, used: 0, parts: [] }
    const local = ((localHour(h) % 24) + 24) % 24
    day.slots[Math.floor(local)] += used
    day.hours += durationMs / HOUR_MS
    day.used += used
    if (used > 0) day.parts.push({ local, used })
    byDay.set(id, day)
  }
  const days = [...byDay.values()].filter(d => d.hours >= (mode === 'daily' ? 4 : 8))
  const peaks = peakTemplate(days, mode === 'complex')
  if (!peaks.length) return null
  if (mode === 'daily') return { calendar: true, peaks, width: PEAK_WIDTH }
  const regular = days.filter(d => d.hours >= 14)
  const weekdays = regular.filter(d => !isWeekend(d.id))
  const weekends = regular.filter(d => isWeekend(d.id))
  const average = list => list.reduce((sum,d) => sum + d.used,0) / list.length
  const weekdayRate = average(weekdays)
  const weekendRate = average(weekends)
  const different = weekdays.length >= 3 && new Set(weekends.map(d =>
    d.id - (new Date(d.id * 24 * HOUR_MS).getUTCDay() === 0 ? 1 : 0))).size >= 2 &&
    Math.max(weekdayRate, weekendRate) > 1.4 * Math.min(weekdayRate, weekendRate)
  const median = list => list.toSorted((a,b)=>a-b)[Math.floor(list.length / 2)]
  const active = regular.filter(d => d.used > 0)
  const middle = median(active.map(d => d.used))
  const heavy = active.filter(d => d.used > 1.6 * middle)
  const last = heavy.slice(-4)
  const gaps = last.slice(1).map((d,i)=>d.id - last[i].id)
  const cadence = gaps.length >= 2 && gaps.every(g => g === 2 || g === 3) &&
    today - last.at(-1).id <= 3
    ? { last: last.at(-1).id, days: median(gaps), peaks: peakTemplate(last, true) } : null
  if (different) return { calendar: true, peaks, width: PEAK_WIDTH,
    weekday: { peaks: peakTemplate(weekdays,true), scale: weekdayRate },
    weekend: { peaks: peakTemplate(weekends,true), scale: weekendRate },
  }
  return { calendar: true, peaks, width: PEAK_WIDTH, cadence }
}

function buildSeries(samples, win, predictRate = false, forecast = null) {
  const end = win.resetAt
  const start = end - win.periodMs
  const balance = []
  let previous
  const gaps = []
  const resets = []
  const points = samples.filter(p => p.id === win.id && p.periodMs === win.periodMs && p.t >= start && p.t <= end &&
    inSampleWindow(p.t, p.resetAt, p.periodMs))
    .sort((a, b) => a.t - b.t)
  for (const p of points) {
    const dt = previous ? p.t - previous.t : 0
    // 同一周期返回的重置时刻可能相差一秒。按横轴范围选点，按相邻采样判定有效性。
    const valid = dt > 0 && dt <= 1.5 * p.interval && p.x <= previous.x
    if (!valid) {
      balance.push([])
      if (previous && dt > 1.5 * p.interval && p.x <= previous.x) {
        gaps.push([[previous.t, previous.x], [p.t, p.x]])
      } else if (dt > 0 && dt <= 1.5 * p.interval && p.x > previous.x) {
        resets.push({ t: p.t, from: previous.x, to: p.x })
      }
    }
    balance.at(-1).push([p.t, p.x])
    previous = p
  }
  // 余额显示每个实测端点；速率仍只取有有效前驱的点，灰色缺口不参与计算。
  const rate = balance.map(run => hourlyRates(run.slice(1))).filter(run => run.length > 0)
  // 预测使用余额未回升的历史端点，允许采样断档，但不跨越余额回升。
  const forecastRun = []
  for (const [index, point] of points.entries()) {
    // 同一时刻以最后一条为准，再和上一个不同时刻的余额比较。
    if (point.t === points[index + 1]?.t) continue
    const previous = forecastRun.at(-1)
    if (previous && point.x > previous[1]) forecastRun.length = 0
    forecastRun.push([point.t, point.x])
  }
  return { id: win.id, start, end, balance, gaps, resets, rate, forecastRate: forecastRate(forecastRun),
    rateProfile: forecast && forecast.mode !== 'simple'
      ? calendarProfile(samples, win, forecast)
      : (forecast?.mode === 'simple' || predictRate) ? consumptionProfile(samples, win) : null }
}

module.exports = { samplesFrom, loadSamples, buildSeries, limitSamples, WEEK_MS, HISTORY_MS,
  SAMPLE_BUDGET_BYTES, MAX_RETAINED_SAMPLE_BYTES, MAX_SAMPLES, MAX_RETAINED_SAMPLES, MAX_HISTORY_READ_BYTES }
