'use strict'

const { test } = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs/promises')
const os = require('node:os')
const path = require('node:path')
const vm = require('node:vm')
const { createRequire } = require('node:module')
const { spawnSync } = require('node:child_process')
const { samplesFrom, loadSamples, buildSeries, limitSamples, HISTORY_MS,
  SAMPLE_BUDGET_BYTES, MAX_RETAINED_SAMPLE_BYTES, MAX_SAMPLES, MAX_RETAINED_SAMPLES,
  MAX_HISTORY_READ_BYTES } = require('../desktop/quota-history.cjs')
const { parseCodexPayload, FIVE_HOUR_MS, WEEKLY_MS } = require('../src/quota.cjs')
const { normalizePreferences, applyPreferencesPatch } = require('../desktop/preferences.cjs')
const { predictedRates, smoothChartPath, rateAtHour } = require('../desktop/quota-format.js')

test('不等距曲线经过采样点，峰谷不越界，平台保持水平', () => {
  assert.equal(smoothChartPath([]), '')
  assert.equal(smoothChartPath([[1, 2]]), 'M1.000 2.000')
  const points = [[1,2], [2,5], [12,8], [12.1,0], [15,0], [20,4]]
  const parts = smoothChartPath(points).split('C')
  assert.equal(parts.length, points.length)
  assert.equal(parts[0].trim(), 'M1.000 2.000')
  for (let i = 1; i < parts.length; i++) {
    const [cx0, cy0, cx1, cy1, x, y] = parts[i].trim().split(/\s+/).map(Number)
    const [x0, y0] = points[i - 1]
    assert.deepEqual([x, y], points[i])
    assert.ok(x0 <= cx0 && cx0 <= cx1 && cx1 <= x)
    const ys = [y0, cy0, cy1, y]
    assert.deepEqual(ys, [...ys].sort((a,b) => y0 <= y ? a-b : b-a))
  }
})

const minute = 60000
const win = { id: 'primary_window', resetAt: 60 * minute, periodMs: 60 * minute }

function historyWithOpen(open) {
  const file = require.resolve('../desktop/quota-history.cjs')
  const module = { exports: {} }
  const realRequire = createRequire(file)
  vm.runInNewContext(require('node:fs').readFileSync(file, 'utf8'), {
    module, exports: module.exports, Buffer,
    require: spec => spec === 'node:fs'
      ? { constants: require('node:fs').constants, promises: { open } }
      : realRequire(spec)
  }, { filename: file })
  return module.exports
}

function historyRecord(time, usedPercent) {
  return { provider: 'codex', timestampMs: time, historyScope: 'fictional-scope',
    data: { windows: [{ id: 'primary_window', usedPercent, resetAt: time + minute, periodMs: 5 * minute }] } }
}

test('大历史文件仅扫描有界尾部并保留原文件', async t => {
  assert.equal(MAX_HISTORY_READ_BYTES, 64 * 1024 * 1024)
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'quota-history-tail-'))
  t.after(() => fs.rm(dir, { recursive: true, force: true }))
  const file = path.join(dir, 'history.jsonl')
  const now = Date.now(), size = MAX_HISTORY_READ_BYTES + 512
  const start = size - MAX_HISTORY_READ_BYTES
  const leading = JSON.stringify(historyRecord(now - 1000, 10)) + '\n'
  const tail = '\n' + JSON.stringify(historyRecord(now, 20)) + '\n'
  const handle = await fs.open(file, 'w')
  await handle.truncate(size)
  const partial = Buffer.from('x' + leading)
  await handle.write(partial, 0, partial.length, start - 1)
  await handle.write(Buffer.from(tail), 0, Buffer.byteLength(tail), size - Buffer.byteLength(tail))
  await handle.close()
  let range
  const history = historyWithOpen(async (...args) => {
    const actual = await fs.open(...args)
    return {
      stat: () => actual.stat(),
      read: (...readArgs) => actual.read(...readArgs),
      createReadStream(options) { range = options; return actual.createReadStream(options) },
      close: () => actual.close()
    }
  })
  const samples = await history.loadSamples(file, now - minute, now, 'fictional-scope')
  assert.equal(samples.length, 1)
  assert.equal(samples[0].x, 80)
  assert.equal(range.start, start)
  assert.equal(range.end, size - 1)
  assert.equal((await fs.stat(file)).size, size)
  const writer = await fs.open(file, 'r+')
  await writer.write(Buffer.from('\n'), 0, 1, start - 1)
  await writer.close()
  const aligned = await history.loadSamples(file, now - minute, now, 'fictional-scope')
  assert.deepEqual(Array.from(aligned, sample => sample.x), [90, 80], 'a complete boundary record is retained')
  const after = await fs.open(file, 'r')
  const buffer = Buffer.alloc(Buffer.byteLength(tail))
  await after.read(buffer, 0, buffer.length, size - buffer.length)
  await after.close()
  assert.equal(buffer.toString(), tail)
})

test('历史读取限制在打开文件的快照范围内，追加不会扩展本次读取', async t => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'quota-history-grow-'))
  t.after(() => fs.rm(dir, { recursive: true, force: true }))
  const file = path.join(dir, 'history.jsonl')
  const now = Date.now()
  const first = JSON.stringify(historyRecord(now - 1000, 20)) + '\n'
  const appended = JSON.stringify(historyRecord(now, 30)) + '\n'
  await fs.writeFile(file, first)
  let range, closed = false
  const history = historyWithOpen(async (...args) => {
    const actual = await fs.open(...args)
    return {
      async stat() {
        const snapshot = await actual.stat()
        await fs.appendFile(file, appended)
        return snapshot
      },
      read: (...readArgs) => actual.read(...readArgs),
      createReadStream(options) { range = options; return actual.createReadStream(options) },
      async close() { closed = true; await actual.close() }
    }
  })
  const samples = await history.loadSamples(file, now - minute, now, 'fictional-scope')
  assert.equal(samples.length, 1)
  assert.equal(samples[0].x, 80)
  assert.equal(range.end, Buffer.byteLength(first) - 1)
  assert.equal(await fs.readFile(file, 'utf8'), first + appended)
  assert.equal(closed, true)
})

test('各个有效段不足一小时，缺测和额度回升后不跨段补足', () => {
  const points = [[0,100], [5,99], [10,98], [17.5,98], [26,97], [30,95], [35,94],
    [40,98], [45,96], [50,96]].map(([t,x]) => ({ ...win, t:t*minute, x, interval:5*minute }))
  const chart = buildSeries(points, win)
  const asMinutes = runs => runs.map(run => run.map(([t,x]) => [t/minute,x]))
  assert.deepEqual(asMinutes(chart.balance), [[[0,100],[5,99],[10,98],[17.5,98]],[[26,97],[30,95],[35,94]],[[40,98],[45,96],[50,96]]])
  assert.deepEqual(chart.resets, [{ t: 40 * minute, from: 94, to: 98 }])
  assert.deepEqual(chart.rate, [])
})

test('旧记录、采样间隔变化、重复时刻与重置窗口', () => {
  const sample = t => ({ provider:'codex', timestampMs:t*minute,
    data:{ windows:[{ ...win, usedPercent:10 }] } })
  const a = samplesFrom(sample(0))[0]
  assert.equal(a.interval,5*minute)
  const b = samplesFrom({ ...sample(12),sampleIntervalMs:10*minute })[0]
  const c = samplesFrom(sample(15))[0]
  assert.deepEqual(buildSeries([a,b,b,c],win).rate,[])
  assert.deepEqual(buildSeries([a,b,c],win).balance,[[[a.t,a.x],[b.t,b.x],[c.t,c.x]]])
  assert.deepEqual(buildSeries([{...a,resetAt:win.resetAt-1000},b],win).balance,[[[a.t,a.x],[b.t,b.x]]])
  assert.deepEqual(buildSeries([{...a,t:-1},b],win).balance,[[[b.t,b.x]]])
  assert.deepEqual(samplesFrom({provider:'glm'}),[])
})

test('缺口只连接实际端点，持平和下降可连，回升留白，单点可作为起点', () => {
  const data = [[3,90],[13,90],[23,85],[33,95],[38,94]]
    .map(([t,x]) => ({ ...win, t:t*minute, x, interval:5*minute }))
  const chart = buildSeries(data,win)
  assert.deepEqual(chart.balance[0],[[3*minute,90]])
  assert.deepEqual(chart.gaps,[
    [[3*minute,90],[13*minute,90]],
    [[13*minute,90],[23*minute,85]]
  ])
  assert.deepEqual(chart.resets, [])
  assert.deepEqual(chart.rate,[])
  assert.deepEqual(buildSeries([],win).gaps,[])
})

test('居中窗口、最新端估算和停用后归零', () => {
  const window = { ...win, resetAt: 180 * minute, periodMs: 180 * minute }
  const samples = Array.from({ length: 25 }, (_, i) => {
    const t = i * 5
    return { ...window, t: t * minute, x: 100 - Math.min(t, 60) / 5, interval: 5 * minute }
  })
  const [trend] = buildSeries(samples, window).rate
  const at = new Map(trend)
  assert.equal(at.get(60 * minute), 6)
  assert.equal(at.get(120 * minute), 0)
  const latestDuringUse = new Map(buildSeries(samples.slice(0, 13), window).rate[0])
  assert.equal(latestDuringUse.get(60 * minute), 12)
})

test('缺口隔开速率计算，半小时后才出现新段', () => {
  const window = { ...win, resetAt: 180 * minute, periodMs: 180 * minute }
  const samples = []
  for (let t = 0; t <= 150; t += 5) {
    if (t > 60 && t < 90) continue
    samples.push({ ...window, t: t * minute, x: 100 - t / 10, interval: 5 * minute })
  }
  const [first, second] = buildSeries(samples, window).rate
  assert.equal(first[0][0], 35 * minute)
  assert.equal(second[0][0], 125 * minute)
  assert.equal(second.at(-1)[1], 6)
})
test('自定义窗口会改变速率、平滑结果和余额预测，断档按设置分段', () => {
  const window = { ...win, resetAt: 180 * minute, periodMs: 180 * minute }
  const data = Array.from({ length: 25 }, (_, i) => ({
    ...window, t: i * 5 * minute, interval: 5 * minute, x: 100 - Math.min(i, 12)
  }))
  const chart = options => buildSeries(data, window, false, false, options)
  const raw = chart({ rateRadius: 10, smoothMinutes: 0, forecastHours: 1 })
  assert.equal(raw.rate[0][0][0], 15 * minute)
  assert.equal(new Map(raw.rate[0]).get(70 * minute), 0)
  assert.ok(new Map(chart({ rateRadius: 10, smoothMinutes: 20 }).rate[0]).get(70 * minute) > 0)
  assert.equal(raw.forecastRate, 0)
  assert.equal(chart({ forecastHours: 2 }).forecastRate, 6)
  const gap = [data[0], data[2]]
  assert.equal(buildSeries(gap, window).gaps.length, 1)
  assert.equal(buildSeries(gap, window, false, false, { gapFactor: 2 }).gaps.length, 0)
})

test('同时段预测按 15 分钟分段，等比例缩放整条曲线并用完整余额', () => {
  const hour = 60 * minute
  const window = { ...win, resetAt: 168 * hour, periodMs: 168 * hour }
  const data = Array.from({ length: 49 }, (_, h) => ({
    ...window, t: h * hour, interval: hour, x: 100 - h - 2 * Math.sin(h * Math.PI / 12)
  }))
  const profile = buildSeries(data, window, true).rateProfile
  assert.ok(profile)
  const points = predictedRates(profile, 0, 12 * hour, 36)
  assert.equal(points.length, 49)
  const scale = points[0][1] / rateAtHour(profile, 0)
  let total = 0
  for (let i = 1; i < points.length; i++) {
    const [t, v] = points[i]
    assert.ok(Math.abs(v - scale * rateAtHour(profile, t / hour)) < 1e-9)
    total += (points[i - 1][1] + v) / 2 * (t - points[i - 1][0]) / hour
  }
  assert.ok(Math.abs(total - 36) < 1e-9)
})

test('新预测参数可恢复，旧版拟合配置迁移后采用同时段默认值', () => {
  const old = normalizePreferences({ tuning: { fitDays: 28, harmonics: 11, predictionMix: 75 } })
  assert.equal(old.tuning.historyDays, 14)
  assert.equal(old.tuning.sigmaMinutes, 90)
  assert.equal(old.tuning.halfLifeDays, 3)
  assert.equal(Object.hasOwn(old.tuning, 'predictionMix'), false)
  assert.equal(Object.hasOwn(old.tuning, 'harmonics'), false)
  const tuning = { gapFactor: 2.3, halfLifeDays: 1.5, smoothMinutes: 0, historyDays: 8, sigmaMinutes: 60 }
  const custom = applyPreferencesPatch(old, { tuning })
  const saved = normalizePreferences(JSON.parse(JSON.stringify(custom)))
  assert.deepEqual(saved.tuning, { ...old.tuning, ...tuning })
  const invalid = { gapFactor: 1.25, halfLifeDays: 0, historyDays: 29, sigmaMinutes: 0 }
  assert.deepEqual(applyPreferencesPatch(saved, { tuning: invalid }), saved)
})

test('两种图表高度独立保存并拒绝无效值', () => {
  const prefs = applyPreferencesPatch(normalizePreferences(null),{balanceChart:'medium',rateChart:'low'})
  assert.equal(normalizePreferences(prefs).balanceChart,'medium')
  assert.equal(applyPreferencesPatch(prefs,{balanceChart:'off',rateChart:'invalid'}).rateChart,'low')
})

test('预测跨过余额下降的断档，余额回升后重新计算', () => {
  const window = { ...win, resetAt: 72 * 60 * minute, periodMs: 72 * 60 * minute }
  const samples = Array.from({ length: 26 }, (_, h) => ({
    ...window, t: h * 60 * minute, x: 100 - h, interval: 60 * minute
  }))
  assert.equal(buildSeries(samples, window).forecastRate, 1)
  assert.equal(buildSeries(samples, window).forecastDurationMs, 24 * 60 * minute)
  const short = buildSeries(samples.slice(0, 24), window)
  assert.equal(short.forecastRate, 1)
  assert.equal(short.forecastDurationMs, 23 * 60 * minute)
  assert.equal(buildSeries(samples.slice(0, 1), window).forecastRate, null)
  assert.equal(buildSeries(samples.filter(p => p.t !== 20 * 60 * minute), window).forecastRate, 1)
  const reset = buildSeries(samples.map((p, i) => i >= 20 ? { ...p, x: 100 - 2 * (i - 20) } : p), window)
  assert.equal(reset.forecastRate, 2)
  assert.equal(reset.forecastDurationMs, 5 * 60 * minute)
  const corrected = [...samples, { ...samples[20], x: 95 }]
  assert.equal(buildSeries(corrected, window).forecastRate, 4)
})
test('预测线和推荐线开关独立保存，旧配置默认启用', () => {
  const defaults = normalizePreferences({ balanceChart: 'high' })
  assert.equal(defaults.showForecast, true)
  assert.equal(defaults.showRecommended, true)
  const changed = applyPreferencesPatch(defaults, { showForecast: false })
  assert.equal(normalizePreferences(changed).showForecast, false)
  assert.equal(changed.showRecommended, true)
  assert.equal(applyPreferencesPatch(changed, { showRecommended: false }).showRecommended, false)
})
test('消耗图对数坐标偏好默认关闭并可保存', () => {
  const defaults = normalizePreferences({})
  assert.equal(defaults.rateLogScale, false)
  const enabled = applyPreferencesPatch(defaults, { rateLogScale: true })
  assert.equal(normalizePreferences(enabled).rateLogScale, true)
  assert.equal(applyPreferencesPatch(enabled, { rateLogScale: 'invalid' }).rateLogScale, true)
})
test('上周使用当前轴起点之前的固定七天，边界不混入本期', () => {
  const h = 3600000, week = 168 * h, boundary = 4 * week + 17 * h
  for (const periodMs of [week, 5 * h]) {
    const win = { id: 'w', periodMs, resetAt: boundary + periodMs }
    const times = [boundary - week - h, boundary - week, boundary - h, boundary, boundary + h]
    const samples = times.map(t => ({ ...win, t, x: 80, interval: h, resetAt: t + h }))
    const series = buildSeries(samples, win, false, true)
    assert.equal(series.start, boundary - week)
    assert.equal(series.end, boundary)
    assert.deepEqual(series.balance.flat().map(([t]) => t), [boundary - week, boundary - h])
  }
})

test('上周每日累计不跨配额窗口，即使下一期余额更低；容忍重置时刻一秒偏差', () => {
  const h = 3600000, periodMs = 5 * h, r = Date.UTC(2026, 11, 5, 12)
  const win = { id: 'primary_window', periodMs, resetAt: r + 2 * periodMs }
  const points = [[-90000, 53, r - 1000], [-30000, 50, r],
    [30000, 40, r + periodMs], [90000, 36, r + periodMs]]
    .map(([offset, x, resetAt]) => ({ ...win, t: r + offset, x, resetAt, interval: 60000 }))
  const series = buildSeries(points, win, false, true)
  assert.deepEqual(series.balance.map(run => run.map(([, x]) => x)), [[53, 50], [40, 36]])
  const { dailyUsage } = require('../desktop/quota-format.js')
  const days = dailyUsage(series.balance, series.start, series.end)
  assert.equal(days.reduce((total, day) => total + day.used, 0), 7)
  assert.equal(days.reduce((total, day) => total + day.observedMs, 0), 120000)
})

test('上周视图缺少真实周期时不生成日期轴', () => {
  for (const window of [{ resetAt: null, periodMs: 3600000 }, { resetAt: Date.now(), periodMs: null }]) {
    const series = buildSeries([], { ...window, id: 'primary_window' }, false, true)
    assert.equal(series.start, null)
    assert.equal(series.end, null)
    assert.deepEqual(series.balance, [])
  }
})

test('每日累计按本地零点拆分，缺测和重置不计为消耗', () => {
  const { dailyUsage } = require('../desktop/quota-format.js')
  const midnight = new Date(2026, 11, 5).getTime()
  const m = 60000
  const start = midnight - 30 * m
  const end = midnight + 48 * 60 * m
  const runs = [
    [[start, 60], [midnight + 10 * m, 56]],
    [[midnight + 70 * m, 50], [midnight + 75 * m, 49]],
    [[midnight + 80 * m, 100], [midnight + 85 * m, 98]]
  ]
  const days = dailyUsage(runs, start, end)
  assert.deepEqual(days.map(day => day.used), [3, 4])
  assert.deepEqual(days.map(day => day.rate), [6, 12])
  assert.equal(days[0].end, midnight)
  assert.equal(days[1].observedEnd, midnight + 85 * m)
  assert.deepEqual(dailyUsage([[[midnight, 50]]], start, end), [])
})

test('同时段曲线学习每日高峰，按非整日剩余时间分配额度', () => {
  const hour = 3600000
  const win = { id: 'week', periodMs: 168 * hour, resetAt: 168 * hour }
  let x = 100
  const samples = Array.from({ length: 73 }, (_, h) => {
    if (h) x -= (h - 1) % 24 < 12 ? 0.8 : 0.1
    return { ...win, t: h * hour, x, interval: hour }
  })
  const profile = buildSeries(samples, win, true).rateProfile
  assert.ok(profile)
  const now = 72.25 * hour
  const end = now + 30.5 * hour
  const points = predictedRates(profile, now, end, 17)
  assert.equal(points[0][0], now)
  assert.equal(points.at(-1)[0], end)
  assert.ok(points[24][1] > points[72][1])
  let area = 0
  for (let i = 1; i < points.length; i++) {
    const [t, rate] = points[i]
    const [prevT, prevRate] = points[i - 1]
    assert.ok(rate >= 0)
    area += (rate + prevRate) / 2 * (t - prevT) / hour
  }
  assert.ok(Math.abs(area - 17) < 1e-9)
  assert.deepEqual(predictedRates(profile, end, end, 17), [])
  assert.deepEqual(predictedRates(profile, now, end, 0), [[now,0],[end,0]])
  const partial = buildSeries(samples.slice(0, 20), win, true).rateProfile
  assert.ok(partial)
  assert.ok(rateAtHour(partial, 6) > rateAtHour(partial, 16))
  assert.deepEqual(predictedRates(null, now, now + 2 * hour, 17), [[now,8.5],[now + 2 * hour,8.5]])
})

test('半衰期按观测时间衰减，回看窗口裁掉较早记录', () => {
  const hour = 60 * minute
  const window = { ...win, periodMs: 168 * hour, resetAt: 168 * hour }
  // 两个相隔 3 天的 12 小时有效时段，旧段速率 3，新段速率 0。
  const samples = [0, 72].flatMap(start => Array.from({ length: 13 }, (_, i) =>
    ({ ...window, t: (start + i) * hour, x: start ? 60 : 100 - 3 * i, interval: hour })))
  const fit = options => buildSeries(samples, window, true, false, options).rateProfile
  assert.ok(Math.abs(rateAtHour(fit({ halfLifeDays: 3 }), 0.5) - 1) < 1e-9)
  assert.ok(Math.abs(rateAtHour(fit({ halfLifeDays: 1 }), 0.5) - 1 / 3) < 1e-9)
  assert.equal(fit({ historyDays: 2 }), null)
})

test('高斯平滑跨过本地午夜，增大半径会摊低尖峰', () => {
  const hour = 60 * minute
  const midnight = new Date(2026, 0, 10).getTime()
  const window = { ...win, periodMs: 168 * hour, resetAt: midnight + 72 * hour }
  const samples = Array.from({ length: 289 }, (_, i) => ({
    ...window, t: midnight + (i - 144) * 5 * minute, x: i <= 144 ? 100 : 99, interval: 5 * minute
  }))
  const fit = sigmaMinutes => buildSeries(samples, window, true, false, { sigmaMinutes }).rateProfile
  const narrow = fit(15)
  const broad = fit(90)
  const center = (midnight + 2.5 * minute) / hour
  assert.ok(rateAtHour(narrow, center) > rateAtHour(broad, center))
  // 峰值前后一个标准差的高度约为峰值的 exp(-1/2)，允许半衰期造成的小幅偏差。
  for (const offset of [-0.25, 0.25]) {
    const ratio = rateAtHour(narrow, center + offset) / rateAtHour(narrow, center)
    assert.ok(Math.abs(ratio - Math.exp(-0.5)) < 0.005)
  }
})

test('预测排除断档、余额回升和不同周期边界的余额差', () => {
  const hour = 60 * minute
  const window = { ...win, periodMs: 168 * hour, resetAt: 168 * hour }
  const samples = [[0, 50], [1, 50], [25, 10], [26, 100], [27, 80]].map(([h, x]) =>
    ({ ...window, t: h * hour, x, interval: hour }))
  samples.at(-1).resetAt += hour
  assert.equal(buildSeries(samples, window, true).rateProfile, null)
})

test('余额预测不把前一周期的最后一个点算入新周期', () => {
  const hour = 3600000
  const current = { ...win, periodMs: 5 * hour, resetAt: 10 * hour }
  const samples = [
    { ...current, resetAt: 5 * hour, t: 5 * hour, x: 89, interval: 5 * minute },
    { ...current, t: 5 * hour + 5 * minute, x: 87, interval: 5 * minute }
  ]
  assert.equal(buildSeries(samples, current).forecastRate, null)
  samples.push({ ...current, resetAt: current.resetAt + 1000, t: 5 * hour + 10 * minute,
    x: 86, interval: 5 * minute })
  assert.equal(buildSeries(samples, current).forecastRate, 12)
})

test('只有五分钟有效消耗也能预测，离线时段的余额下降不计入速率', () => {
  const hour = 3600000
  const window = { ...win, periodMs: 168 * hour, resetAt: 168 * hour }
  const samples = [[0, 99], [5 * minute, 98], [27 * hour, 87]].map(([t, x]) =>
    ({ ...window, t, x, interval: 5 * minute }))
  for (const data of [samples.slice(0, 2), samples]) {
    const profile = buildSeries(data, window, true).rateProfile
    assert.ok(profile)
    assert.ok(profile.every(rate => Math.abs(rate - 12) < 1e-9))
  }
  assert.equal(buildSeries(samples.slice(0, 1), window, true).rateProfile, null)
  assert.equal(buildSeries(samples.map(p => ({ ...p, x: 99 })), window, true).rateProfile, null)
})

test('10 分钟采样在满 24 小时前后都可预测', () => {
  const hour = 3600000
  const win = { id: 'week', periodMs: 168 * hour, resetAt: 168 * hour }
  const points = Array.from({ length: 145 }, (_, i) => ({
    ...win, t: i * 10 * minute, x: 100 - i / 100, interval: 10 * minute
  }))
  assert.ok(buildSeries(points, win, true).rateProfile)
  points.at(-1).t--
  assert.ok(buildSeries(points, win, true).rateProfile)
})

test('异常历史的未来时间、超长间隔、超大行和其他账号均被跳过', async t => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'quota-history-test-'))
  t.after(() => fs.rm(dir, { recursive: true, force: true }))
  const file = path.join(dir, 'history.jsonl')
  const now = Date.UTC(2026, 11, 8)
  const window = { id: 'primary_window', periodMs: 168 * 3600000, resetAt: now + 3600000, usedPercent: 10 }
  const record = (timestampMs, historyScope, sampleIntervalMs = 5 * minute) => ({
    timestampMs, sampleIntervalMs, historyScope, provider: 'codex', data: { windows: [window] }
  })
  const lines = [
    record(now - HISTORY_MS - 1, 'a'),
    record(now - minute, 'a', 20 * 365 * 24 * 3600000),
    record(now + 20 * 365 * 24 * 3600000, 'a'),
    record(now - minute, 'b'),
    record(now - minute, undefined),
    record(now - 2 * minute, 'a')
  ].map(JSON.stringify)
  lines.push('x'.repeat(1024 * 1024 + 1), JSON.stringify(record(now, 'a')))
  await fs.writeFile(file, lines.join('\n') + '\n')
  const loaded = await loadSamples(file, now - HISTORY_MS, now, 'a')
  assert.deepEqual(loaded.map(s => s.t), [now - 2 * minute, now])
  assert.equal(samplesFrom(record(now, 'a', 20 * 365 * 24 * 3600000)).length, 0)
  assert.equal(samplesFrom({ ...record(now, 'a'), data: { windows: [{ ...window, periodMs: HISTORY_MS }] } }).length, 0)
  const malformed = [
    { ...window, t: now, x: 100, interval: 20 * 365 * 24 * 3600000 },
    { ...window, t: now + 20 * 365 * 24 * 3600000, x: 90, interval: 20 * 365 * 24 * 3600000 }
  ]
  assert.equal(buildSeries(malformed, window, true).rateProfile, null)
})

test('采样须属于自身窗口，重置前后一秒的容差有明确边界', () => {
  const hour = 3600000, end = 8 * 24 * hour, period = 168 * hour
  const record = t => ({
    provider: 'codex', timestampMs: t,
    data: { windows: [{ id: 'secondary_window', usedPercent: 10, resetAt: end, periodMs: period }] }
  })
  for (const t of [end - period - 1000, end - period, end, end + 1000])
    assert.equal(samplesFrom(record(t)).length, 1)
  for (const t of [end - period - 1001, end + 1001])
    assert.equal(samplesFrom(record(t)).length, 0)

  const stale = Array.from({ length: 145 }, (_, i) => ({
    id: 'secondary_window', resetAt: end, periodMs: period,
    t: end + 8 * 24 * hour + i * 10 * minute, x: 100 - i / 100, interval: 10 * minute
  }))
  const current = { id: 'secondary_window', periodMs: period, resetAt: stale.at(-1).t + hour }
  assert.equal(buildSeries(stale, current, true).rateProfile, null)
})

test('Team 单周窗口保留 28 天采样，旧错误时长不混入新周窗口', async t => {
  const hour = 3600000, base = Date.UTC(2026, 10, 1)
  const samples = []
  let current
  for (let n = 0; n < 4 * 7 * 48; n++) {
    const t = base + n * hour / 2
    const resetAt = base + (Math.floor(n / (7 * 48)) + 1) * 7 * 24 * hour
    const data = parseCodexPayload({ plan_type: 'team', rate_limit: {
      primary_window: { used_percent: (n % (7 * 48)) / 10, reset_at: resetAt / 1000,
        limit_window_seconds: 604800 }, secondary_window: null
    } })
    samples.push(...samplesFrom({ provider: 'codex', timestampMs: t, sampleIntervalMs: hour / 2, data }))
    current = data.windows[0]
  }
  assert.equal(current.periodMs, WEEKLY_MS)
  assert.equal(samples.length, 1344)
  assert.ok(buildSeries(samples, current, true).rateProfile)
  const last = samples.at(-1)
  const legacyWrongPeriod = { ...last, t: last.t - 1000, periodMs: FIVE_HOUR_MS }
  const expected = buildSeries(samples, current, true)
  const withLegacy = buildSeries([...samples, legacyWrongPeriod], current, true)
  assert.deepEqual(withLegacy.balance, expected.balance)
  assert.deepEqual(withLegacy.rate, expected.rate)
  assert.deepEqual(withLegacy.rateProfile, expected.rateProfile)
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'quota-team-history-'))
  t.after(() => fs.rm(dir, { recursive: true, force: true }))
  const file = path.join(dir, 'history.jsonl')
  const record = (time, win) => ({ provider: 'codex', timestampMs: time, sampleIntervalMs: hour / 2,
    historyScope: 'fictional-scope', data: { windows: [win] } })
  const text = [
    record(legacyWrongPeriod.t, { ...current, periodMs: FIVE_HOUR_MS }),
    record(last.t, current)
  ].map(row => JSON.stringify(row)).join('\n') + '\n'
  await fs.writeFile(file, text)
  const loaded = await loadSamples(file, legacyWrongPeriod.t, last.t, 'fictional-scope')
  assert.equal(loaded.length, 2, 'legacy record is retained on disk and can still be read')
  assert.deepEqual(buildSeries(loaded, current).balance, [[[last.t, last.x]]])
  assert.equal(await fs.readFile(file, 'utf8'), text, 'reading does not rewrite historical data')
})

test('巨大字段不会被保留，样本总预算独立于数量上限', async t => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'quota-history-budget-'))
  t.after(() => fs.rm(dir, { recursive: true, force: true }))
  const file = path.join(dir, 'history.jsonl')
  const now = Date.now(), hour = 3600000
  const label = 'L'.repeat(256 * 1024)
  const record = i => ({
    timestampMs: now - (127 - i) * minute, provider: 'codex', historyScope: 'v2:fixture',
    data: { windows: [{ id: 'primary_window', label: label + i, usedPercent: 20,
      resetAt: now + hour, periodMs: 168 * hour }] }
  })
  const handle = await fs.open(file, 'w')
  try {
    for (let i = 0; i < 128; i++) await handle.writeFile(JSON.stringify(record(i)) + '\n')
  } finally {
    await handle.close()
  }
  const script = `
    const { loadSamples, HISTORY_MS } = require(${JSON.stringify(require.resolve('../desktop/quota-history.cjs'))})
    ;(async () => {
      global.gc()
      const before = process.memoryUsage().heapUsed
      const samples = await loadSamples(process.argv[1], Number(process.argv[2]) - HISTORY_MS, Number(process.argv[2]), 'v2:fixture')
      global.gc()
      console.log(JSON.stringify({ count: samples.length, heap: process.memoryUsage().heapUsed - before,
        fields: Object.keys(samples[0]), sample: JSON.stringify(samples[0]) }))
    })().catch(error => { console.error(error); process.exitCode = 1 })
  `
  const child = spawnSync(process.execPath, ['--expose-gc', '-e', script, file, String(now)], { encoding: 'utf8' })
  assert.equal(child.status, 0, child.stderr)
  const result = JSON.parse(child.stdout)
  assert.equal(result.count, 128)
  assert.deepEqual(result.fields, ['id', 'resetAt', 'periodMs', 't', 'x', 'interval'])
  assert.ok(result.sample.length < 256)
  assert.ok(result.heap < 8 * 1024 * 1024, `retained heap ${result.heap}`)
  assert.ok(MAX_RETAINED_SAMPLES < MAX_SAMPLES)
  assert.ok(MAX_RETAINED_SAMPLES * SAMPLE_BUDGET_BYTES <= MAX_RETAINED_SAMPLE_BYTES)
  const items = Array.from({ length: MAX_RETAINED_SAMPLES + 2 }, (_, i) => i)
  const limited = limitSamples(items)
  assert.equal(limited.length, MAX_RETAINED_SAMPLES)
  assert.equal(limited[0], 2)
})

test('读取历史按总字节预算逐出最早采样', async t => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'quota-history-cap-'))
  t.after(() => fs.rm(dir, { recursive: true, force: true }))
  const file = path.join(dir, 'history.jsonl')
  const now = Date.now(), count = MAX_RETAINED_SAMPLES / 2 + 1, hour = 3600000
  const handle = await fs.open(file, 'w')
  try {
    let lines = []
    for (let i = 0; i < count; i++) {
      lines.push(JSON.stringify({ timestampMs: now - count + i, provider: 'codex', historyScope: 'v2:fixture',
        data: { windows: ['primary_window', 'secondary_window'].map(id => ({
          id, usedPercent: 20, resetAt: now + hour, periodMs: 168 * hour
        })) } }))
      if (lines.length === 1000) {
        await handle.writeFile(lines.join('\n') + '\n')
        lines = []
      }
    }
    if (lines.length) await handle.writeFile(lines.join('\n') + '\n')
  } finally {
    await handle.close()
  }
  const loaded = await loadSamples(file, now - HISTORY_MS, now, 'v2:fixture')
  assert.equal(loaded.length, MAX_RETAINED_SAMPLES)
  assert.equal(loaded[0].t, now - count + 1)
  assert.equal(loaded.at(-1).t, now - 1)
  const script = `
    const { loadSamples, HISTORY_MS } = require(${JSON.stringify(require.resolve('../desktop/quota-history.cjs'))})
    ;(async () => {
      global.gc()
      const before = process.memoryUsage().heapUsed
      const samples = await loadSamples(process.argv[1], Number(process.argv[2]) - HISTORY_MS, Number(process.argv[2]), 'v2:fixture')
      global.gc()
      console.log(JSON.stringify({ count: samples.length, heap: process.memoryUsage().heapUsed - before }))
    })().catch(error => { console.error(error); process.exitCode = 1 })
  `
  const child = spawnSync(process.execPath, ['--expose-gc', '-e', script, file, String(now)], { encoding: 'utf8' })
  assert.equal(child.status, 0, child.stderr)
  const measured = JSON.parse(child.stdout)
  assert.equal(measured.count, MAX_RETAINED_SAMPLES)
  assert.ok(measured.heap < MAX_RETAINED_SAMPLE_BYTES, `retained heap ${measured.heap}`)
})

test('夏令时切换与非整点时区按本地日相位预测并保持积分', () => {
  const script = `
    process.env.TZ = process.argv[1]
    const { buildSeries } = require(${JSON.stringify(require.resolve('../desktop/quota-history.cjs'))})
    const { predictedRates } = require(${JSON.stringify(require.resolve('../desktop/quota-format.js'))})
    const H = 3600000, base = Date.parse(process.argv[2]), samples = []
    let x = 100
    for (let n = 0; n <= 28 * 48; n++) {
      const t = base + n * H / 2, cycle = Math.floor(n / 336)
      if (n % 336 === 0) x = 100
      else if (new Date(t - H / 4).getHours() === 9) x -= 0.5
      samples.push({ id: 'week', t, x, interval: H / 2, periodMs: 168 * H,
        resetAt: base + (cycle + 1) * 168 * H })
    }
    const win = samples.at(-1), now = win.t
    const profile = buildSeries(samples, win, true).rateProfile
    const points = predictedRates(profile, now, win.resetAt, 100)
    const firstDay = points.filter(p => p[0] < now + 24 * H)
    const peak = new Date(firstDay.reduce((a, b) => a[1] > b[1] ? a : b)[0])
    let area = 0
    for (let i = 1; i < points.length; i++)
      area += (points[i-1][1] + points[i][1]) / 2 * (points[i][0] - points[i-1][0]) / H
    console.log(JSON.stringify({ hour: peak.getHours(), minute: peak.getMinutes(), area }))
  `
  for (const [zone, start] of [
    ['America/New_York', '2026-10-05T12:00:00Z'],
    ['America/New_York', '2026-02-09T12:00:00Z'],
    ['Asia/Kathmandu', '2026-10-05T00:00:00Z']
  ]) {
    const child = spawnSync(process.execPath, ['-e', script, zone, start], { encoding: 'utf8' })
    assert.equal(child.status, 0, child.stderr)
    const result = JSON.parse(child.stdout)
    assert.equal(result.hour, 9, `${zone} ${start}`)
    assert.ok(Math.abs(result.minute - 30) <= 15, `${zone} ${start}`)
    assert.ok(Math.abs(result.area - 100) < 1e-9)
  }
})
