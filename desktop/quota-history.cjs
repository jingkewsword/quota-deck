'use strict'

const fs = require('node:fs')
const HOUR_MS = 3600000
const WEEK_MS = 168 * HOUR_MS
const HISTORY_MS = 4 * WEEK_MS
const MAX_INTERVAL_MS = HOUR_MS
const { normalizeTuning } = require('./preferences.cjs')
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
  for (const w of windows) {
    const id = w?.id === 'primary_window' ? 'primary_window'
      : w?.id === 'secondary_window' ? 'secondary_window' : null
    if (!id || result.some(sample => sample.id === id) ||
        !Number.isFinite(w.usedPercent) || w.usedPercent < 0 || w.usedPercent > 100 ||
        !inSampleWindow(record.timestampMs, w.resetAt, w.periodMs)) continue
    result.push({
      id, resetAt: w.resetAt, periodMs: w.periodMs,
      t: record.timestampMs, x: 100 - w.usedPercent, interval
    })
    if (result.length === 2) break
  }
  return result
}

async function loadSamples(file, since, until = Date.now(), scope, onSample) {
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
      const accepted = samplesFrom(record)
      if (accepted.length && onSample) onSample(record, accepted)
      for (const sample of accepted) {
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
function hourlyRates(run, tuning) {
  const radius = tuning.rateRadius * 60000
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
    const from = time - radius
    if (from < run[0][0]) continue
    const to = Math.min(time + radius, run.at(-1)[0])
    rates.push([time, (valueFrom(from) - valueTo(to)) * HOUR_MS / (to - from)])
  }
  // 累计梯形面积，两个窗口端点只向前走，平滑耗时不随窗口宽度增长。
  const halfWidth = tuning.smoothMinutes * 30000
  if (!halfWidth || rates.length < 2) return rates
  const areaUntil = () => {
    let i = 1
    let area = 0
    return time => {
      while (i < rates.length - 1 && rates[i][0] < time) {
        const [t0, v0] = rates[i - 1]
        const [t1, v1] = rates[i++]
        area += (v0 + v1) * (t1 - t0) / 2
      }
      const [t0, v0] = rates[i - 1]
      const [t1, v1] = rates[i]
      const value = v0 + (v1 - v0) * (time - t0) / (t1 - t0)
      return area + (v0 + value) * (time - t0) / 2
    }
  }
  const leftArea = areaUntil()
  const rightArea = areaUntil()
  return rates.map(([time]) => {
    const from = Math.max(time - halfWidth, rates[0][0])
    const to = Math.min(time + halfWidth, rates.at(-1)[0])
    return [time, Math.max(0, rightArea(to) - leftArea(from)) / (to - from)]
  })
}

function balanceForecast(run, tuning) {
  if (run.length < 2) return { forecastRate: null, forecastDurationMs: 0 }
  const [lastTime, lastBalance] = run.at(-1)
  const from = Math.max(run[0][0], lastTime - tuning.forecastHours * HOUR_MS)
  const durationMs = lastTime - from
  let i = 1
  while (run[i][0] < from) i++
  const [t0, x0] = run[i - 1]
  const [t1, x1] = run[i]
  const beginning = x0 + (x1 - x0) * (from - t0) / (t1 - t0)
  return { forecastRate: Math.max(0, beginning - lastBalance) * HOUR_MS / durationMs, forecastDurationMs: durationMs }
}
// 按本地时刻汇总到 5 分钟格。消耗量和观测时长用同一衰减权重，
// 让长短不一的采样间隔按实际覆盖时间参与平均。
function consumptionProfile(samples, win, tuning) {
  const matches = p => p.id === win.id && p.periodMs === win.periodMs &&
    inSampleWindow(p.t, p.resetAt, p.periodMs)
  const latest = samples.findLast(matches)
  const dayMs = 24 * HOUR_MS
  if (!latest || latest.t - samples.find(matches).t < dayMs) return null

  const cutoff = latest.t - tuning.historyDays * dayMs
  const slotMs = 5 * 60000
  const count = dayMs / slotMs
  const used = new Float64Array(count)
  const hours = new Float64Array(count)
  let previous
  let observedMs = 0
  for (const sample of samples) {
    if (sample.id !== win.id || sample.periodMs !== win.periodMs) continue
    const prior = previous
    previous = matches(sample) ? sample : undefined
    if (!previous || !prior || sample.t <= cutoff) continue
    const dt = sample.t - prior.t
    if (!Number.isSafeInteger(sample.interval) || sample.interval <= 0 ||
        sample.interval > MAX_INTERVAL_MS || dt <= 0 || dt > sample.interval * tuning.gapFactor ||
        sample.x > prior.x || Math.abs(sample.resetAt - prior.resetAt) > WINDOW_TOLERANCE_MS) continue
    const from = Math.max(prior.t, cutoff)
    observedMs += sample.t - from
    for (let t = from; t < sample.t;) {
      const end = Math.min(sample.t, (Math.floor(t / slotMs) + 1) * slotMs)
      const mid = (t + end) / 2
      const clock = new Date(mid)
      const slot = clock.getHours() * 12 + Math.floor(clock.getMinutes() / 5)
      const weight = 2 ** ((mid - latest.t) / (dayMs * tuning.halfLifeDays))
      const duration = (end - t) * weight
      used[slot] += (prior.x - sample.x) * duration / dt
      hours[slot] += duration / HOUR_MS
      t = end
    }
  }

  const total = used.reduce((sum, value) => sum + value, 0)
  // 离线时段和重置边界不计入有效观测。沿用旧版至少 24 小时实测的门槛。
  if (observedMs < dayMs || !(total > 0)) return null
  const mean = total / hours.reduce((sum, value) => sum + value, 0)
  // 环形距离使午夜两侧相邻。附近没有观测的时段回退到全局均值。
  const kernel = Array.from({ length: count }, (_, i) => {
    const distance = Math.min(i, count - i) * 5
    return Math.exp(-0.5 * (distance / tuning.sigmaMinutes) ** 2)
  })
  return Array.from({ length: count }, (_, i) => {
    let amount = 0
    let duration = 0
    for (let j = 0; j < count; j++) {
      const weight = kernel[Math.abs(i - j)]
      amount += used[j] * weight
      duration += hours[j] * weight
    }
    return duration > 1e-8 ? amount / duration : mean
  })
}

function buildSeries(samples, win, predictRate = false, lastWeek = false, options) {
  const tuning = normalizeTuning(options)
  // Missing boundaries must not be coerced to epoch zero in the historical view.
  if (lastWeek && (!Number.isFinite(win.resetAt) || !(win.resetAt > 0) ||
      !Number.isFinite(win.periodMs) || !(win.periodMs > 0))) {
    return { id: win.id, start: null, end: null, lastWeek, balance: [], gaps: [], resets: [],
      rate: [], forecastRate: null, rateProfile: null }
  }
  const end = lastWeek ? win.resetAt - win.periodMs : win.resetAt
  const start = end - (lastWeek ? WEEK_MS : win.periodMs)
  const balance = []
  let previous
  const gaps = []
  const resets = []
  const points = samples.filter(p => p.id === win.id && p.periodMs === win.periodMs && p.t >= start && (lastWeek ? p.t < end : p.t <= end) &&
    inSampleWindow(p.t, p.resetAt, p.periodMs))
    .sort((a, b) => a.t - b.t)
  for (const p of points) {
    const dt = previous ? p.t - previous.t : 0
    // 同一周期返回的重置时刻可能相差一秒。按横轴范围选点，按相邻采样判定有效性。
    // A previous-week chart spans multiple real quota windows (e.g. five-hour quotas).
    // A lower balance at the first observation in a new window is not an observed delta.
    const sameWindow = previous && Math.abs(p.resetAt - previous.resetAt) <= WINDOW_TOLERANCE_MS
    const valid = sameWindow && dt > 0 && dt <= tuning.gapFactor * p.interval && p.x <= previous.x
    if (!valid) {
      balance.push([])
      if (sameWindow && dt > tuning.gapFactor * p.interval && p.x <= previous.x) {
        gaps.push([[previous.t, previous.x], [p.t, p.x]])
      } else if (dt > 0 && dt <= tuning.gapFactor * p.interval && p.x > previous.x) {
        resets.push({ t: p.t, from: previous.x, to: p.x })
      }
    }
    balance.at(-1).push([p.t, p.x])
    previous = p
  }
  // 余额显示每个实测端点；速率仍只取有有效前驱的点，灰色缺口不参与计算。
  const rate = balance.map(run => hourlyRates(run.slice(1), tuning)).filter(run => run.length > 0)
  // 预测使用余额未回升的历史端点，允许采样断档，但不跨越余额回升。
  const forecastRun = []
  // 周期刚重置时，前一周期的最后一条采样仍可能落入横轴的边界。
  // 余额预测只使用当前周期的采样，不能把两次额度窗口之间的差值当作用量。
  const forecastPoints = lastWeek ? [] : points.filter(point =>
    Math.abs(point.resetAt - win.resetAt) <= WINDOW_TOLERANCE_MS)
  for (const [index, point] of forecastPoints.entries()) {
    // 同一时刻以最后一条为准，再和上一个不同时刻的余额比较。
    if (point.t === forecastPoints[index + 1]?.t) continue
    const previous = forecastRun.at(-1)
    if (previous && point.x > previous[1]) forecastRun.length = 0
    forecastRun.push([point.t, point.x])
  }
  return { id: win.id, start, end, lastWeek, balance, gaps, resets, rate, ...balanceForecast(forecastRun, tuning),
    rateProfile: predictRate ? consumptionProfile(samples, win, tuning) : null }
}

// The caller serializes appends. Inspect only the tail, including across
// process restarts. Never repair or truncate a partial or malformed row.
async function appendSample(file, record, current = async () => true) {
  const handle = await fs.promises.open(file, 'a+', 0o600)
  try {
    const { size } = await handle.stat()
    const tail = Buffer.alloc(Math.min(size, 128 * 1024))
    if (size && (await handle.read(tail, 0, tail.length, size - tail.length)).bytesRead !== tail.length)
      throw new Error('无法读取历史文件末尾')
    const lines = tail.toString('utf8').split('\n')
    let duplicate = false
    for (let i = lines.length - 1; i >= (size > tail.length ? 1 : 0); i--) {
      if (!lines[i]) continue
      let row
      try { row = JSON.parse(lines[i]) } catch { continue }
      if (row?.provider !== record.provider || row.historyScope !== record.historyScope) continue
      const age = record.timestampMs - row.timestampMs
      duplicate = Number.isSafeInteger(row.timestampMs) && age >= 0 && age < 30000 &&
        require('node:util').isDeepStrictEqual(row.data, record.data)
      break
    }
    const prefix = size && tail.at(-1) !== 10 ? '\n' : ''
    const line = prefix + JSON.stringify(record) + '\n'
    if (!(await current())) return 'changed'
    if (duplicate) return 'duplicate'
    await handle.appendFile(line)
    await handle.sync()
    return 'saved'
  } finally { await handle.close() }
}

module.exports = { appendSample, samplesFrom, loadSamples, buildSeries, limitSamples, WEEK_MS, HISTORY_MS,
  SAMPLE_BUDGET_BYTES, MAX_RETAINED_SAMPLE_BYTES, MAX_SAMPLES, MAX_RETAINED_SAMPLES, MAX_HISTORY_READ_BYTES }
