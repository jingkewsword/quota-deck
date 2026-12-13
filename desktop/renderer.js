'use strict'

const format = window.QuotaFormat
const charts = window.QuotaCharts
const surface = document.querySelector('#surface')
const cards = document.querySelector('#cards')
const footerText = document.querySelector('#footer-text')
const refreshButton = document.querySelector('#refresh')
const lockButton = document.querySelector('#lock')
const tooltip = document.querySelector('#tooltip')
let tooltipTarget = null

function hideTooltip() {
  tooltipTarget?.removeAttribute('aria-describedby')
  tooltipTarget = null
  tooltip.hidden = true
}

function showTooltip(target) {
  if (target === tooltipTarget) return
  hideTooltip()
  tooltipTarget = target
  tooltip.textContent = target.dataset.tooltip
  tooltip.hidden = false
  target.setAttribute('aria-describedby', 'tooltip')
  positionTooltip(target)
}

function positionTooltip(target, pointer) {
  const anchor = pointer ? { top: pointer.clientY, bottom: pointer.clientY, right: pointer.clientX + 12 }
    : target.getBoundingClientRect()
  const { width, height } = tooltip.getBoundingClientRect()
  const above = anchor.top - height - 7
  const top = above >= 6 ? above : anchor.bottom + 7
  tooltip.style.left = `${Math.max(6, Math.min(innerWidth - width - 6, pointer ? anchor.right : anchor.right - width))}px`
  tooltip.style.top = `${Math.max(6, Math.min(innerHeight - height - 6, top))}px`
}

for (const type of ['pointerover', 'focusin']) {
  surface.addEventListener(type, (event) => {
    const target = event.target.closest('[data-tooltip]')
    if (target && !windowGesture && !reorder && !event.buttons) showTooltip(target)
  })
}
for (const type of ['pointerout', 'focusout']) {
  surface.addEventListener(type, (event) => {
    if (tooltipTarget?.contains(event.target) && !tooltipTarget.contains(event.relatedTarget))
      hideTooltip()
  })
}
surface.addEventListener('pointermove', event => {
  if (tooltipTarget?.contains(event.target)) positionTooltip(tooltipTarget, event)
})
surface.addEventListener('pointerleave', hideTooltip)
window.addEventListener('resize', hideTooltip)
window.addEventListener('blur', hideTooltip)
cards.addEventListener('scroll', hideTooltip)
surface.addEventListener('pointerdown', hideTooltip)

const PROVIDER_TITLES = { glm: 'GLM Coding Plan', codex: 'OpenAI Codex' }
const cardNodes = new Map()
let state = null
let windowGesture = null
let suppressTitleClick = false
const MOVE_THRESHOLD = 4
// 拖动手柄调序：卡片跟随指针，指针越过另一张卡中线时交换。
let reorder = null

function el(tag, className, text) {
  const node = document.createElement(tag)
  if (className) node.className = className
  if (text !== undefined) node.textContent = text
  return node
}

const SVG_NS = 'http://www.w3.org/2000/svg'
function svgEl(tag, className, attributes = {}) {
  const node = document.createElementNS(SVG_NS, tag)
  if (className) node.setAttribute('class', className)
  for (const [name, value] of Object.entries(attributes)) node.setAttribute(name, value)
  return node
}

function prefs() {
  return (
    state?.preferences || {
      fontSize: 'medium',
      showMcp: false,
      codexDaily: false,
      cardOpacity: 'medium',
      visible: ['glm', 'codex'],
      collapsed: { glm: false, codex: false },
      order: ['glm', 'codex']
    }
  )
}

// 折叠时标题行右侧的摘要：主窗口百分比，离线或无数据时降级显示。
function providerSummary(provider) {
  if (!provider) return { text: '…', level: null }
  if (provider.error && !provider.data) return { text: '离线', level: 'offline' }
  const data = provider.data
  const window = data?.tokenWindow || data?.windows?.[0]
  if (!window) return { text: '暂无额度', level: null }
  return {
    text: `${Math.round(window.usedPercent)}%`,
    level: format.levelForUsed(window.usedPercent)
  }
}

// 所有 API 派生文本（level、planType、error）都经 textContent 写入，
// 不使用 innerHTML，来源数据无法注入标记。
function historyChart(kind, height, series, codex, renderTime = Date.now()) {
  const balance = kind === 'balance'
  const label = balance ? '余额' : '消耗'
  const unit = balance ? '%' : ' % / h'
  const runs = series[kind]
  const tuning = prefs().tuning
  const section = el('div', 'history-chart')
  section.dataset.kind = kind
  section.dataset.height = height
  const caption = el('div', 'chart-caption')
  const latestBalance = series.balance.at(-1)?.at(-1)
  const showRecommendation = !series.lastWeek && !balance && prefs().showRecommended !== false && Boolean(latestBalance)
  const resetAt = series.naturalEnd ?? series.end
  const recommendation = now => showRecommendation && now < series.end && now >= series.start
    ? Math.max(0, latestBalance[1]) * 3600000 / (resetAt - now) : null
  const predict = showRecommendation && prefs().predictRate
  const guidePoints = now => {
    const rate = recommendation(now)
    if (rate == null) return []
    const guide = predict ? format.predictedRates(series.rateProfile, now, resetAt, latestBalance[1])
      : [[now, rate], [resetAt, rate]]
    return series.naturalEnd ? charts.clipGuide(guide, series.end) : guide
  }
  const dailyMode = series.naturalEnd || balance || !codex ? 'off' : (prefs().dailyUsageMode ?? 'off')
  const days = dailyMode === 'off' ? [] : format.dailyUsage(series.balance, series.start, series.end)
  const dailyRate = dailyMode === 'rate'
  const dailyRateMax = dailyRate ? days.reduce((top, day) => Math.max(top, Math.ceil(day.rate)), 1) : 1
  const initialGuide = guidePoints(renderTime)
  const peak = balance ? 100 : runs.reduce((top, run) =>
    run.reduce((n, point) => Math.max(n, Math.ceil(point[1])), top),
    initialGuide.reduce((top, point) => Math.max(top, Math.ceil(point[1])), dailyRateMax))
  const max = balance ? 100 : charts.axis(series, peak)
  const scale = `0–${max}${unit}`
  const value = el('span', 'chart-value', scale)
  caption.append(el('span', '', label), value)
  const plot = el('div', 'chart-plot')
  const svg = svgEl('svg', '', { viewBox: '0 0 1000 100', preserveAspectRatio: 'none',
    role: 'img', 'aria-label': label + '，' + scale })
  plot.append(svg)
  const px = t => 1000 * (t - series.start) / (series.end - series.start)
  const logarithmic = !balance && prefs().rateLogScale === true
  const py = v => 97 - 94 * (logarithmic ? Math.log1p(Math.max(0, v)) / Math.log1p(max) : v / max)
  if (dailyMode !== 'off') {
    const ceiling = Math.max(100, ...days.map(day => Math.ceil(day.used)))
    const edges = []
    const lastSample = latestBalance?.[0]
    for (const day of days) {
      const top = dailyRate ? py(day.rate) : 97 - 94 * day.used / ceiling
      const right = Math.min(day.end, lastSample)
      const label = day.label + ' 已记录消耗 ' + format.formatNumber(day.used) + '%'
        + (dailyRate ? ' · 日均速率 ' + format.formatNumber(day.rate) + ' % / h' : '')
      const bar = svgEl('rect', 'chart-daily-bar', {
        x: px(day.start), y: top, width: px(right) - px(day.start), height: 97 - top,
        role: 'img', 'aria-label': label
      })
      bar.dataset.tooltip = label
      svg.append(bar)
      edges.push('M' + px(day.start) + ' ' + py(0) + ' V' + top + ' H' + px(right) + ' V' + py(0))
    }
    if (edges.length) svg.append(svgEl('path', 'chart-daily-edge', {
      d: edges.join(' '), 'vector-effect': 'non-scaling-stroke', 'aria-hidden': 'true'
    }))
  }
  svg.append(svgEl('path', 'chart-zero', { d: 'M0 ' + py(0) + ' H1000', 'vector-effect': 'non-scaling-stroke' }))
  const guideHit = svgEl('path', 'chart-guide-hit', { 'vector-effect': 'non-scaling-stroke' })
  // 用与折线相同的时间轴定位，宽命中区超出端点时取端点值。
  function trackGuide(describe) {
    function update(event) {
      const box = svg.getBoundingClientRect()
      if (!box.width) return
      const t = series.start + (event.clientX - box.left) / box.width * (series.end - series.start)
      const text = describe(t)
      if (!text || text === guideHit.dataset.tooltip) return
      guideHit.dataset.tooltip = text
      if (tooltipTarget === guideHit) {
        tooltip.textContent = text
        positionTooltip(guideHit, event)
      }
    }
    guideHit.addEventListener('pointerover', update)
    guideHit.addEventListener('pointermove', update)
  }
  if (showRecommendation) {
    const guide = svgEl('path', 'chart-recommended', {
      'vector-effect': 'non-scaling-stroke', role: 'img'
    })
    svg.append(guide)
    let displayedPoints = initialGuide
    if (predict) trackGuide(time => {
      if (displayedPoints.length < 2) return
      const first = displayedPoints[0][0]
      const last = displayedPoints.at(-1)[0]
      const t = Math.max(first, Math.min(last, time))
      const rate = charts.guideRate(displayedPoints, t)
      return format.formatDateTime(t) + ' · 预测速率 ' + format.formatNumber(rate * 24) + ' % / 天' +
        (series.rateProfile ? '' : '（均摊）')
    })
    section.updateRecommendation = now => {
      const points = now === renderTime ? initialGuide : guidePoints(now)
      displayedPoints = points
      if (!points.length) {
        guide.setAttribute('display', 'none')
        guideHit.setAttribute('display', 'none')
        return
      }
      if (points.some(point => point[1] > max)) {
        section.replaceWith(historyChart(kind, height, series, codex, now))
        return
      }
      guide.removeAttribute('display')
      guide.setAttribute('d', points.map(([t, v], i) => (i ? 'L' : 'M') + px(t) + ' ' + py(v)).join(' '))
      guideHit.removeAttribute('display')
      guideHit.setAttribute('d', guide.getAttribute('d'))
      guide.dataset.tooltip = predict
        ? (series.rateProfile ? '预测速率线 · 按历史同时段用量分配剩余额度' : '预测速率线 · 按剩余时间均摊')
        : '推荐速率 ' + format.formatNumber(points[0][1] * 24) + ' % / 天'
      guide.setAttribute('aria-label', guide.dataset.tooltip)
      guideHit.dataset.tooltip = guide.dataset.tooltip
    }
    section.updateRecommendation(renderTime)
  }
  if (!series.lastWeek && balance && prefs().showForecast !== false && latestBalance && Number.isFinite(series.forecastRate)) {
    const forecast = svgEl('path', 'chart-forecast', {
      'vector-effect': 'non-scaling-stroke', role: 'img'
    })
    svg.append(forecast)
    const diamond = el('span', 'chart-forecast-marker')
    diamond.setAttribute('role', 'img')
    diamond.tabIndex = 0
    plot.append(diamond)
    const duration = series.forecastDurationMs
    const windowLabel = duration % 3600000 === 0 ? (duration / 3600000) + ' 小时'
      : duration < 60000 ? '不足 1 分钟' : format.formatCountdown(duration)
    const basis = '（根据' + (duration < 60000 ? '' : ' ') + windowLabel + '用量估计）'
    let forecastStart, forecastEnd
    trackGuide(time => {
      const t = Math.max(forecastStart, Math.min(forecastEnd, time))
      const remaining = Math.max(0, latestBalance[1] - series.forecastRate * (t - forecastStart) / 3600000)
      return format.formatDateTime(t) + ' · 预计余额 ' + format.formatNumber(remaining) + '%\n' + forecast.dataset.tooltip
    })
    section.updateForecast = now => {
      const age = now - latestBalance[0]
      if (now < series.start || now >= series.end || age < 0 ||
          age > prefs().tuning.gapFactor * state.intervalMinutes * 60000) {
        diamond.hidden = true
        forecast.setAttribute('display', 'none')
        guideHit.setAttribute('display', 'none')
        return
      }
      const rate = series.forecastRate
      const depletionTime = rate > 0 ? now + latestBalance[1] / rate * 3600000 : null
      const reachesZero = depletionTime !== null && depletionTime <= series.end
      const endTime = reachesZero ? depletionTime : series.end
      forecastStart = now
      forecastEnd = endTime
      const endBalance = reachesZero ? 0 : Math.max(0, latestBalance[1] - rate * (endTime - now) / 3600000)
      forecast.removeAttribute('display')
      forecast.setAttribute('d', 'M' + px(now) + ' ' + py(latestBalance[1]) +
        ' L' + px(endTime) + ' ' + py(endBalance))
      guideHit.removeAttribute('display')
      guideHit.setAttribute('d', forecast.getAttribute('d'))
      forecast.dataset.tooltip = reachesZero
        ? '预计 ' + format.formatDateTime(depletionTime) + ' 耗尽' + basis
        : (series.naturalEnd ? '预计券到期时剩余 ' : '预计重置时剩余 ') + format.formatNumber(endBalance) + '%' + basis
      diamond.hidden = !reachesZero
      if (!diamond.hidden) {
        diamond.style.left = (px(endTime) / 10) + '%'
        diamond.style.top = py(0) + '%'
        diamond.dataset.tooltip = forecast.dataset.tooltip
        diamond.setAttribute('aria-label', forecast.dataset.tooltip)
      }
      forecast.setAttribute('aria-label', forecast.dataset.tooltip)
      guideHit.dataset.tooltip = forecast.dataset.tooltip
    }
    section.updateForecast(renderTime)
  }
  const latest = runs.at(-1)?.at(-1)
  if (latest && !series.lastWeek) {
    plot.dataset.sampleTime = latest[0]
    plot.style.setProperty('--chart-now-top', py(latest[1]) + '%')
    plot.style.setProperty('--chart-zero', py(0) + '%')
  }
  if (balance && runs.length) {
    const gapLines = []
    const gapAreas = []
    for (const [[t0, v0], [t1, v1]] of series.gaps) {
      const x0 = px(t0)
      const line = 'M' + x0 + ' ' + py(v0) + ' L' + px(t1) + ' ' + py(v1)
      gapLines.push(line)
      gapAreas.push(line + ' V' + py(0) + ' H' + x0 + ' Z')
    }
    if (gapLines.length) {
      svg.append(svgEl('path', 'chart-gap-area', { d: gapAreas.join(' ') }),
        svgEl('path', 'chart-gap-line', { d: gapLines.join(' '), 'vector-effect': 'non-scaling-stroke' }))
    }
    const [t, v] = runs[0][0]
    svg.append(svgEl('path', 'chart-start', {
      d: 'M' + px(t) + ' ' + py(0) + ' V' + py(v), 'vector-effect': 'non-scaling-stroke'
    }))
  }
  if (!balance && runs.length > 1) {
    const edges = []
    for (let i = 1; i < runs.length; i++) {
      for (const [t, v] of [runs[i - 1].at(-1), runs[i][0]]) {
        edges.push('M' + px(t) + ' ' + py(0) + ' V' + py(v))
      }
    }
    svg.append(svgEl('path', 'chart-gap-edge', { d: edges.join(' '), 'vector-effect': 'non-scaling-stroke' }))
  }
  const path = []
  const areas = []
  for (const run of runs) {
    const line = format.smoothChartPath(run.map(([t, v]) => [px(t), py(v)]))
    // 单点只画圆点；有长度的曲线各自闭合到零线，保留段间空白。
    path.push(run.length === 1 ? line + ' h0' : line)
    if (run.length > 1) areas.push(line + ' V' + py(0) + ' H' + px(run[0][0]).toFixed(3) + ' Z')
  }
  if (path.length) {
    if (areas.length) svg.append(svgEl('path', 'chart-area', { d: areas.join(' ') }))
    svg.append(svgEl('path', 'chart-line', { d: path.join(' '), 'vector-effect': 'non-scaling-stroke' }))
    plot.addEventListener('pointermove', event => {
      const box = plot.getBoundingClientRect()
      const t = series.start + (event.clientX - box.left) / box.width * (series.end - series.start)
      const tolerance = (series.end - series.start) / box.width * 2
      const run = runs.find(r => t >= r[0][0] - tolerance && t <= r.at(-1)[0] + tolerance)
      if (!run) { value.textContent = scale; return }
      const nearest = run.reduce((a, b) => Math.abs(a[0] - t) < Math.abs(b[0] - t) ? a : b)
      value.textContent = format.formatDateTime(nearest[0]) + ' · ' +
        Number(nearest[1].toFixed(2)) + unit
    })
    plot.addEventListener('pointerleave', () => { value.textContent = scale })
  } else {
    const empty = series.lastWeek && !latestBalance ? '上周暂无记录' : balance ? '暂无连续有效采样' : '需连续有效采样满 ' + tuning.rateRadius + ' 分钟'
    if (!initialGuide.length) plot.append(el('span', 'chart-empty', empty))
  }
  if (balance) {
    for (const reset of series.resets) {
      const marker = el('span', 'chart-reset')
      marker.style.left = (px(reset.t) / 10) + '%'
      marker.style.top = py(reset.to) + '%'
      marker.style.height = (py(reset.from) - py(reset.to)) + '%'
      marker.dataset.tooltip = format.formatClock(reset.t) + ' 检测到重置 · ' +
        reset.from + '% → ' + reset.to + '%（+' + format.formatNumber(reset.to - reset.from) + '%）'
      marker.setAttribute('aria-label', marker.dataset.tooltip)
      marker.setAttribute('role', 'img')
      marker.tabIndex = 0
      plot.append(marker)
    }
  }
  if (section.updateRecommendation || section.updateForecast) svg.append(guideHit)
  section.append(caption, plot)
  return section
}

function addHistoryCharts(parent, series, showDates, kinds, codex = false) {
  if (!series || !(series.end > series.start)) return
  let shown = false
  for (const kind of ['balance', 'rate']) {
    if (kinds && !kinds[kind]) continue
    const height = prefs()[kind + 'Chart']
    if (height && height !== 'off') { parent.append(historyChart(kind, height, series, codex)); shown = true }
  }
  if (showDates && shown) {
    const dates = el('div', 'chart-dates')
    dates.append(el('span', '', format.formatDateTime(series.start)), el('span', '', format.formatDateTime(series.end)))
    parent.append(dates)
  }
}

function weekSwitch(selected) {
  const group = el('div', 'week-switch')
  group.setAttribute('role', 'group')
  group.setAttribute('aria-label', '周额度时间范围')
  for (const untilExpiry of [false, true]) {
    const button = el('button', '', untilExpiry ? '券前' : '整周')
    button.type = 'button'
    button.setAttribute('aria-pressed', String(selected === untilExpiry))
    button.addEventListener('click', () => {
      if (untilExpiry !== selected) window.quotaDeck.preferences({ untilExpiry })
    })
    group.append(button)
  }
  return group
}

function windowBlock(win, now, options = {}) {
  if (options.series?.lastWeek) {
    const series = options.series
    const node = el('div', 'window window-last-week')
    node.append(el('div', 'window-label', win.label + ' · 上周'))
    if (!(series.end > series.start)) {
      node.append(el('div', 'note', '缺少当前窗口的时间信息，无法定位上周用量'))
      return node
    }
    addHistoryCharts(node, series, false, undefined, true)
    // Both charts are off by default. Show observed consumption without overriding the preference.
    if (prefs().balanceChart === 'off' && prefs().rateChart === 'off') {
      const observed = format.dailyUsage(series.balance, series.start, series.end)
      node.append(el('div', 'history-summary', observed.length
        ? '已记录消耗 ' + format.formatNumber(observed.reduce((sum, day) => sum + day.used, 0)) + '%'
        : '上周暂无连续有效采样'))
    }
    const bar = el('div', 'bar')
    const separators = el('div', 'bar-seps')
    const days = el('div', 'bar-days')
    const duration = series.end - series.start
    for (const day of format.daySegments(series.end, duration)) {
      if (day.start > series.start) {
        const separator = el('span', 'bar-sep')
        separator.style.left = (day.start - series.start) / duration * 100 + '%'
        separators.append(separator)
      }
      const label = el('span', 'bar-day', day.label)
      label.style.flex = '0 0 ' + (day.end - day.start) / duration * 100 + '%'
      days.append(label)
    }
    bar.append(separators)
    node.append(bar, days)
    return node
  }
  const node = el('div', 'window')
  const expiry = charts.credit(win, options, now)
  const deadline = prefs().untilExpiry && expiry
  if (expiry) node.dataset.nextCredit = expiry
  let series = options.series
  if (series && options.owner) series = { ...series, owner: options.owner }
  if (deadline) {
    node.dataset.creditEnd = deadline
    if (series) series = { ...series, naturalEnd: series.end, end: deadline }
  }
  const hourly = options.codex && win.periodMs === 5 * 3600000
  if (hourly) node.dataset.hourly = '1'
  node.dataset.level = format.levelForUsed(win.usedPercent)
  node.dataset.resetAt = Number.isFinite(win.resetAt) ? String(win.resetAt) : ''
  node.dataset.periodMs = Number.isFinite(win.periodMs) ? String(win.periodMs) : ''
  if (Array.isArray(options.creditExpiries))
    node.dataset.creditExpiries = JSON.stringify(options.creditExpiries)
  const daily = hourly || Boolean(deadline) || (options.daily === true && win.periodMs === 7 * format.DAY_MS)
  if (daily) node.classList.add('window-daily')
  const head = el('div', 'window-head')
  head.append(
    el('span', 'window-label', win.label),
    el('span', 'window-percent', `${Math.round(win.usedPercent)}%`)
  )
  const bar = el('div', 'bar')
  const fill = el('div', 'bar-fill')
  fill.style.width = `${Math.min(100, Math.max(0, win.usedPercent))}%`
  bar.append(fill)
  // 时间进度预估层：按窗口已流逝比例推算的预期用量位置。
  if (node.dataset.resetAt && node.dataset.periodMs) bar.append(el('div', 'bar-expected'))
  // 自然日块的边界分隔线：位置随首尾不满一天变化，覆盖在进度条与预估层之上。
  if (daily) bar.append(el('div', 'bar-seps'))
  // 标记层是进度条的兄弟：菱形标记比进度条高，不能被它的 overflow 裁掉。
  const row = el('div', 'bar-row')
  row.append(bar)
  if (node.dataset.resetAt && node.dataset.periodMs && node.dataset.creditExpiries)
    row.append(el('div', 'bar-resets'))
  const meta = el('div', 'window-meta')
  if (expiry) head.insertBefore(weekSwitch(prefs().untilExpiry), head.lastChild)
  node.append(head)
  addHistoryCharts(node, series, !daily, options.chartKinds, options.codex)
  node.append(row, meta)
  if (daily) node.insertBefore(el('div', 'bar-days'), meta)
  updateWindowMeta(node, now)
  return node
}

function updateTimeProgress(node, now) {
  const end = Number(node.dataset.creditEnd || node.dataset.resetAt)
  const start = Number(node.dataset.resetAt) - Number(node.dataset.periodMs)
  const percent = format.expectedPercent(end, end - start, now)
  if (percent === null) return
  const width = percent + '%'
  node.style.setProperty('--time-progress', width)
  for (const plot of node.querySelectorAll('.chart-plot[data-sample-time]')) {
    const age = now - Number(plot.dataset.sampleTime)
    plot.toggleAttribute('data-current', age >= 0 && age <= prefs().tuning.gapFactor * state.intervalMinutes * 60000)
  }
  for (const chart of node.querySelectorAll('.history-chart[data-kind=rate]')) chart.updateRecommendation?.(now)
  for (const chart of node.querySelectorAll('.history-chart[data-kind=balance]')) chart.updateForecast?.(now)
  const ghost = node.querySelector('.bar-expected')
  if (ghost) ghost.style.width = width
}

function updateWindowMeta(node, now) {
  const meta = node.querySelector('.window-meta')
  if (!meta) return
  const resetAt = Number(node.dataset.resetAt)
  if (!Number.isFinite(resetAt) || resetAt <= 0) {
    meta.textContent = node.dataset.meta || ''
    return
  }
  const start = resetAt - Number(node.dataset.periodMs)
  const deadline = Number(node.dataset.creditEnd)
  const end = deadline || resetAt
  const periodMs = end - start
  updateTimeProgress(node, now)
  const segments = charts.ticks(end, periodMs, Boolean(deadline || node.dataset.hourly))
  const seps = node.querySelector('.bar-seps')
  if (seps)
    seps.replaceChildren(
      ...segments.slice(0, -1).map(({ end }) => {
        const line = el('span', 'bar-sep')
        line.style.left = `${((end - start) / periodMs) * 100}%`
        return line
      })
    )
  const days = node.querySelector('.bar-days')
  if (days) {
    // 块按本地自然日划分（首尾不满一天），标签宽度与实际块宽一致；今天所在块高亮。
    days.replaceChildren(
      ...segments.map(({ label, start: from, end }) => {
        const day = el('span', 'bar-day', label)
        day.style.flex = `0 0 ${(((end - from) / periodMs) * 100).toFixed(4)}%`
        if (now >= from && now < end) day.classList.add('is-today')
        return day
      })
    )
  }
  const resets = node.querySelector('.bar-resets')
  if (resets) {
    let expiries = []
    try {
      expiries = JSON.parse(node.dataset.creditExpiries) || []
    } catch {
      expiries = []
    }
    resets.replaceChildren(
      ...(deadline ? [{ percent: 100, at: deadline }] : format.inPeriodResets(expiries, resetAt, periodMs, now)).map(({ percent, at }) => {
        const marker = svgEl('svg', 'bar-reset', { viewBox: '0 0 12 12' })
        marker.style.left = `${percent}%`
        marker.dataset.tooltip = `本周期内有重置券可用：${format.formatDateTime(at)} 到期`
        marker.append(svgEl('path', '', { d: 'M6 1.4 10.6 6 6 10.6 1.4 6Z' }))
        return marker
      })
    )
  }
  // 倒计时居左、重置时间居右；时间进度只画在进度条预估层里，不再进文字。
  meta.replaceChildren(
    el('span', 'meta-countdown', `${format.formatCountdown(resetAt - now)}后重置`),
    el('span', 'meta-reset-at', deadline ? '券到期 ' + format.formatDateTime(deadline) : format.formatDateTime(resetAt))
  )
}

function providerNote(provider) {
  if (!provider) return { kind: 'pending', text: '等待数据…' }
  if (provider.stale && provider.data)
    return { kind: 'stale', text: `显示 ${format.formatClock(provider.dataAt)} 采集的数据` }
  if (provider.needsAuthorization) return { kind: 'error', text: '请先在「设置 → 供应商」中配置 API。' }
  if (provider.error && !provider.data)
    return { kind: 'error', text: provider.error === '请在右键菜单配置 API Key'
      ? '请在「设置 → 供应商」中配置 API Key'
      : `查询失败：${provider.error}` }
  if (provider.error && provider.data)
    return { kind: 'stale', text: `查询失败：${provider.error}；显示 ${format.formatClock(provider.dataAt)} 数据` }
  return null
}

const expandedExtras = new Set()

function extraFooter(body, id, data) {
  const extra = state.extraProviders?.find(item => item.id === id)
  if (!extra) return
  const footer = el('div', 'extra-footer')
  const expanded = id === 'glm' ? prefs().showMcp : expandedExtras.has(id)
  if ((data?.windows?.length || 0) > 1 || data?.details?.length || data?.others?.length) {
    const toggle = el('button', 'extra-action', expanded ? '收起额外用量' : '展开额外用量')
    toggle.type = 'button'
    toggle.addEventListener('click', () => {
      if (id === 'glm') window.quotaDeck.preferences({ showMcp: !prefs().showMcp })
      else {
        if (expandedExtras.has(id)) expandedExtras.delete(id)
        else expandedExtras.add(id)
        render(state)
      }
    })
    footer.append(toggle)
  }
  if (extra.hasWebsite) {
    const website = el('button', 'extra-action extra-website', '打开网站')
    website.type = 'button'
    website.addEventListener('click', () => window.quotaDeck.openExtraWebsite(id))
    footer.append(website)
  }
  if (footer.children.length) body.append(footer)
}

function updateCardBody(card, provider, now) {
  const body = card.querySelector('.card-body')
  body.replaceChildren()
  const note = providerNote(provider)
  if (note) {
    const noteNode = el('div', 'note', note.text)
    noteNode.dataset.kind = note.kind
    body.append(noteNode)
    if (note.kind !== 'stale') {
      if (card.dataset.provider === 'codex') {
        for (const series of state.charts || []) {
          if (series.lastWeek) {
            body.append(windowBlock({ label: 'Codex' }, now, { series }))
            continue
          }
          const period = el('div', 'history-period')
          period.dataset.resetAt = series.end
          period.dataset.periodMs = series.end - series.start
          addHistoryCharts(period, series, true, undefined, true)
          updateTimeProgress(period, now)
          body.append(period)
        }
      }
      extraFooter(body, card.dataset.provider, provider?.data)
      return
    }
  }
  const data = provider?.data
  if (!data) return
  const id = card.dataset.provider
  if (id === 'glm') {
    if (data.tokenWindow)
      body.append(windowBlock({ label: '5h 窗口', ...data.tokenWindow }, now))
    if (prefs().showMcp) {
      for (const other of data.others || []) {
        const line = el('div', 'quota-line')
        line.append(el('span', 'name', other.label))
        line.append(el('span', 'value', `${other.current}/${other.total}（剩 ${other.remaining}）`))
        body.append(line)
      }
    }
    extraFooter(body, id, data)
  } else if (id === 'codex') {
    const expiries = Array.isArray(data.creditExpiries) ? data.creditExpiries : []
    for (const win of data.windows || [])
      body.append(windowBlock(win, now, {
        codex: true, credits: data.credits, daily: prefs().codexDaily, creditExpiries: expiries,
        series: state.charts?.find(series => series.id === win.id)
      }))
    if (Number.isFinite(data.credits)) {
      // 左侧是最近一张可用券的到期提示，右侧是总数；悬浮查看各券到期日。
      const line = el('div', 'quota-line credit-line')
      line.append(
        el(
          'span',
          'name',
          data.credits > 0 ? format.creditExpiryLabel(expiries) : '重置券'
        ),
        el('span', 'value', `余 ${data.credits} 张可用`)
      )
      if (data.credits > 0) {
        line.tabIndex = 0
        line.dataset.tooltip = format.creditExpiryTooltip(data.credits, expiries)
      }
      body.append(line)
    }
  } else {
    const windows = data.windows || []
    const display = state.extraProviders?.find(item => item.id === id)?.display || {}
    for (const win of windows.slice(0, expandedExtras.has(id) ? 3 : 1)) body.append(windowBlock(win, now, {
      daily: display.daily, chartKinds: display,
      series: state.extraCharts?.[id]?.find(series => series.id === win.id), owner: id
    }))
    if (expandedExtras.has(id)) {
      for (const detail of data.details || []) {
        const line = el('div', 'quota-line')
        line.append(el('span', 'name', detail.label), el('span', 'value', `${detail.current}/${detail.total}（剩 ${detail.remaining}）`))
        body.append(line)
      }
    }
    extraFooter(body, id, data)
  }
}

function updateCard(card, provider, now) {
  const id = card.dataset.provider
  card.querySelector('.card-title').textContent = PROVIDER_TITLES[id] || state.extraProviders?.find(item => item.id === id)?.name || id
  const collapsed = prefs().collapsed[id] === true
  card.dataset.collapsed = String(collapsed)
  const head = card.querySelector('.card-head')
  head.setAttribute('aria-expanded', String(!collapsed))
  const chip = card.querySelector('.plan-chip')
  const chipText = id === 'glm' ? provider?.data?.level : provider?.data?.planType
  chip.textContent = chipText || ''
  chip.hidden = !chipText
  const summary = card.querySelector('.head-summary')
  const { text, level } = providerSummary(provider)
  summary.textContent = text
  if (level) summary.dataset.level = level
  else delete summary.dataset.level
  updateCardBody(card, provider, now)
}

const animations = new WeakMap()
function settle(card, previousTop) {
  animations.get(card)?.cancel()
  const dy = previousTop - card.getBoundingClientRect().top
  if (Math.abs(dy) < 1 || matchMedia('(prefers-reduced-motion: reduce)').matches) return
  const animation = card.animate([{ transform: 'translateY(' + dy + 'px)' }, { transform: 'translateY(0)' }],
    { duration: 180, easing: 'cubic-bezier(.22,.75,.25,1)' })
  animations.set(card, animation)
}

function finishReorder(save = true) {
  if (!reorder) return
  const { card, pointerId, startOrder } = reorder
  reorder = null
  const offset = card.getBoundingClientRect().top
  card.classList.remove('dragging')
  card.style.removeProperty('transform')
  settle(card, offset)
  if (cards.hasPointerCapture(pointerId)) cards.releasePointerCapture(pointerId)
  if (!save) return
  const visibleOrder = [...cards.children].map((node) => node.dataset.provider)
  if (visibleOrder.every((id, index) => id === startOrder[index])) return
  // 保存完整排列，隐藏卡保留原来的槽位。
  const order = prefs().order.map((id) =>
    prefs().visible.includes(id) ? visibleOrder.shift() : id
  )
  state.preferences.order = order
  window.quotaDeck.preferences({ order })
}

// 指针捕获在这里靠不住：实测按下时请求的捕获通常不会生效，偶尔生效也会在按键还按着时丢失。
// 所以拖动不依赖它——移动与结束都监听在 window 的捕获阶段，不管事件目标在哪都能收到；
// 「丢失指针捕获」本身不再视为拖动结束，只有松手、取消，或出现不带按键的移动才结束。
function onReorderMove(event) {
  if (reorder?.pointerId !== event.pointerId) return
  if ((event.buttons & 1) === 0) return finishReorder()
  const { card, y } = reorder
  const direction = Math.sign(event.clientY - y)
  reorder.y = event.clientY
  const follow = () => {
    const top = event.clientY - reorder.startY + reorder.startTop + cards.scrollTop - reorder.scroll
    card.style.transform = 'translateY(' + (top - card.offsetTop) + 'px)'
  }
  follow()
  if (!direction) return
  // 只比较拖动方向的邻卡，避免一次移动触发交换后又换回去。
  let neighbor = direction < 0 ? card.previousElementSibling : card.nextElementSibling
  while (neighbor) {
    const rect = neighbor.getBoundingClientRect()
    if ((event.clientY - (rect.top + rect.height / 2)) * direction <= 0) break
    cards.insertBefore(card, direction < 0 ? neighbor : neighbor.nextElementSibling)
    settle(neighbor, rect.top)
    follow()
    neighbor = direction < 0 ? card.previousElementSibling : card.nextElementSibling
  }
}
window.addEventListener('pointermove', onReorderMove, true)
for (const type of ['pointerup', 'pointercancel']) {
  window.addEventListener(type, (event) => {
    if (reorder?.pointerId === event.pointerId) finishReorder()
  }, true)
}

function createCard(provider) {
  const section = el('section', 'provider-card')
  section.dataset.provider = provider
  const headRow = el('div', 'card-head-row')
  const head = el('button', 'card-head')
  head.type = 'button'
  const chevron = el('span', 'chevron')
  chevron.setAttribute('aria-hidden', 'true')
  const title = el('h2', 'card-title', PROVIDER_TITLES[provider] || state.extraProviders?.find(item => item.id === provider)?.name || provider)
  const chip = el('span', 'plan-chip')
  const summary = el('span', 'head-summary')
  head.append(chevron, title, chip, summary)
  const grip = el('span', 'grip')
  grip.setAttribute('role', 'button')
  grip.setAttribute('aria-label', '拖动调整卡片顺序')
  grip.dataset.tooltip = '拖动调整顺序'
  headRow.append(head, grip)
  const body = el('div', 'card-body')
  section.append(headRow, body)
  head.addEventListener('click', (event) => {
    if (suppressTitleClick && event.detail > 0) return
    if (!state) return
    // 乐观更新本地状态，避免等主进程回推造成闪烁。
    const collapsed = prefs().collapsed[provider] !== true
    state.preferences.collapsed[provider] = collapsed
    render(state)
    window.quotaDeck.preferences({ collapsed: { [provider]: collapsed } })
  })
  grip.addEventListener('pointerdown', (event) => {
    if (event.button !== 0 || !event.isPrimary || windowGesture) return
    // 捕获不可靠时，在窗口外松手收不到 pointerup，上一次拖动会遗留到这里：先结算再开始新的。
    finishReorder()
    event.preventDefault()
    // 仍然请求指针捕获：它生效时，指针移出窗口后的移动也会送达；不生效也不影响拖动。
    cards.setPointerCapture(event.pointerId)
    animations.get(section)?.cancel()
    reorder = {
      card: section,
      scroll: cards.scrollTop,
      startTop: section.offsetTop,
      startY: event.clientY,
      pointerId: event.pointerId,
      y: event.clientY,
      startOrder: [...cards.children].map((node) => node.dataset.provider)
    }
    section.classList.add('dragging')
  })
  return section
}

function applyAppearance({ fontSize, cardOpacity }) {
  document.body.style.setProperty('--font-base', fontSize + 'px')
  document.body.style.setProperty('--card-alpha', String(cardOpacity / 100))
}

function render(next) {
  const restoreSwitch = document.activeElement?.matches('.week-switch button:focus-visible')
  state = next
  const now = Date.now()
  document.body.classList.toggle('locked', state.locked)
  document.body.dataset.theme = state.resolvedTheme ?? (prefs().theme === 'light' ? 'light' : 'dark')
  lockButton.setAttribute('aria-pressed', String(state.locked))
  lockButton.dataset.tooltip = state.locked ? '解锁位置和大小' : '锁定位置和大小'
  if (tooltipTarget === lockButton) tooltip.textContent = lockButton.dataset.tooltip
  document.body.classList.toggle('refreshing', state.refreshing === true)
  document.body.dataset.demo = String(state.demo)
  applyAppearance(state.appearance)
  document.title = state.demo ? 'Quota Deck · 演示' : 'Quota Deck'
  const order = prefs().order
  const visible = prefs().visible || []
  if (next.locked) endWindowGesture()
  if (
    reorder &&
    (visible.length !== reorder.startOrder.length ||
      !reorder.startOrder.every((id) => visible.includes(id)))
  )
    finishReorder(false)
  for (const id of order) {
    if (!cardNodes.has(id)) cardNodes.set(id, createCard(id))
  }
  for (const [id, node] of cardNodes) {
    if (!order.includes(id) || !visible.includes(id)) node.remove()
  }
  if (reorder) {
    // 拖动调序进行中：只更新内容，不动 DOM 顺序。
    for (const id of order) updateCard(cardNodes.get(id), state.providers?.[id], now)
  } else {
    order.filter((id) => visible.includes(id)).forEach((id, index) => {
      const node = cardNodes.get(id)
      updateCard(node, state.providers?.[id], now)
      if (cards.children[index] !== node) cards.insertBefore(node, cards.children[index] || null)
    })
  }
  if (restoreSwitch) cards.querySelector('.week-switch [aria-pressed=true]')?.focus({ preventScroll: true })
  renderFooter(now)
  if (tooltipTarget && !tooltipTarget.isConnected) hideTooltip()
}

const footer = document.querySelector('#footer')
let previousHeight, previousWidth, scheduled = false
// The scroll viewport stretches when pinned and shrinks when capped. Neither
// its height nor scrollHeight can tell how far a tall window should shrink.
function contentHeight() {
  const frame = getComputedStyle(surface)
  const list = getComputedStyle(cards)
  const padding = style => parseFloat(style.paddingTop) + parseFloat(style.paddingBottom)
  const gap = Math.max(0, cards.children.length - 1) * parseFloat(list.rowGap)
  let total = padding(frame) + padding(list) + gap + parseFloat(getComputedStyle(footer).marginTop)
  for (const card of cards.children) total += card.getBoundingClientRect().height
  total += footer.getBoundingClientRect().height
  return Math.ceil(total) + 2
}

function scheduleFit() {
  if (scheduled) return
  scheduled = true
  requestAnimationFrame(() => {
    scheduled = false
    if (!state || state.refreshing || !cards.children.length || surface.inert || document.body.dataset.dock ||
        !Object.values(state.providers).some(Boolean)) return
    const height = contentHeight()
    const widthChanged = previousWidth !== undefined && previousWidth !== innerWidth
    const changed = previousHeight !== height
    previousHeight = height
    previousWidth = innerWidth
    // A content change can resize the window. A manual resize or unlock alone cannot.
    if (!changed || widthChanged || state.locked || windowGesture || reorder) return
    window.quotaDeck.fit({ height, viewportWidth: innerWidth, viewportHeight: innerHeight })
  })
}

const sizeObserver = new ResizeObserver(scheduleFit)
sizeObserver.observe(footer)
new MutationObserver(records => {
  for (const record of records) {
    for (const card of record.removedNodes) sizeObserver.unobserve(card)
    for (const card of record.addedNodes) sizeObserver.observe(card)
  }
  scheduleFit()
}).observe(cards, { childList: true })

function renderFooter(now) {
  if (!state) {
    footerText.textContent = ''
    return
  }
  document.body.classList.toggle('floating-footer', prefs().floatingFooter)
  const label = cards.querySelector('[data-provider="codex"] .head-summary')
  if (label) {
    const data = state.providers?.codex?.data
    const warning = prefs().collapsed.codex && data?.credits > 0 &&
      data.creditExpiries?.some(t => t > now && t - now <= format.DAY_MS)
    label.toggleAttribute('data-expiring', Boolean(warning))
    if (warning) {
      label.dataset.tooltip = '有重置券将在 24 小时内到期'
      label.setAttribute('aria-label', label.textContent + '，' + label.dataset.tooltip)
    } else {
      delete label.dataset.tooltip
      label.removeAttribute('aria-label')
    }
  }
  scheduleFit()
  const parts = []
  if (state.demo) parts.push('演示数据')
  if (state.observer) parts.push('只读跟随')
  if (Number.isFinite(state.fetchedAt)) parts.push(`${format.formatClock(state.fetchedAt)} 已更新`)
  if (state.refreshing) parts.push('刷新中…')
  else if (Number.isFinite(state.nextRefreshAt))
    parts.push(format.formatRefreshIn(state.nextRefreshAt - now))
  footerText.textContent = parts.join(' · ')
}

// 倒计时是相对时长：本地每 30 秒重算，不依赖主进程推送。
function tick() {
  if (!state) return
  const now = Date.now()
  for (const node of cards.querySelectorAll('.window')) updateWindowMeta(node, now)
  if ([...cards.querySelectorAll('[data-next-credit]')].some(n => now >= Number(n.dataset.nextCredit))) {
    render(state)
    return
  }
  for (const node of cards.querySelectorAll('.history-period')) updateTimeProgress(node, now)
  renderFooter(now)
}

function beginWindowGesture(event, target, { edge, waitForDrag } = {}) {
  target.setPointerCapture(event.pointerId)
  windowGesture = {
    target,
    pointerId: event.pointerId,
    press: waitForDrag ? { x: event.clientX, y: event.clientY } : null
  }
  if (!waitForDrag) document.body.classList.add('gesture-active')
  if (edge) window.quotaDeck.resizeStart(edge)
  else window.quotaDeck.moveStart()
}

function endWindowGesture() {
  if (!windowGesture) return
  const { target, pointerId } = windowGesture
  windowGesture = null
  if (target.hasPointerCapture(pointerId)) target.releasePointerCapture(pointerId)
  document.body.classList.remove('gesture-active')
  window.quotaDeck.gestureEnd()
}

document.querySelector('#settings').addEventListener('click', () => window.quotaDeck.openSettings())
lockButton.addEventListener('click', () => {
  if (state) window.quotaDeck.lock(!state.locked)
})
refreshButton.addEventListener('click', () => window.quotaDeck.refresh())
window.addEventListener('contextmenu', (event) => {
  event.preventDefault()
  hideTooltip()
  window.quotaDeck.contextMenu()
})
window.addEventListener('keydown', (event) => {
  if (event.key === 'Escape') {
    if (tooltipTarget) hideTooltip()
    else window.quotaDeck.lock(true)
  }
  if (event.key === 'F10' && event.shiftKey) {
    event.preventDefault()
    window.quotaDeck.openSettings()
  }
})

window.addEventListener('blur', () => {
  endWindowGesture()
  finishReorder()
})
window.addEventListener('pointermove', (event) => {
  if (windowGesture?.pointerId !== event.pointerId) return
  if ((event.buttons & 1) === 0) return endWindowGesture()
  const { press } = windowGesture
  if (press) {
    if (Math.hypot(event.clientX - press.x, event.clientY - press.y) <= MOVE_THRESHOLD) return
    windowGesture.press = null
    suppressTitleClick = true
    document.body.classList.add('gesture-active')
  }
  window.quotaDeck.gestureStep()
})
for (const type of ['pointerup', 'pointercancel']) {
  window.addEventListener(type, (event) => {
    if (windowGesture?.pointerId === event.pointerId) endWindowGesture()
  })
}
surface.addEventListener('pointerdown', (event) => {
  if (event.button !== 0 || !event.isPrimary) return
  suppressTitleClick = false
  if (!state || state.locked || windowGesture) return
  // 手柄上的按下由它自己的监听开始拖动，这里不能再结算，否则刚开始的拖动会被立刻结束。
  if (event.target.closest('.grip')) return
  finishReorder()
  const title = event.target.closest('.card-head')
  if (title) return beginWindowGesture(event, title, { waitForDrag: true })
  if (event.target.closest('button, .credit-line')) return
  const handle = event.target.closest('.resize')
  event.preventDefault()
  beginWindowGesture(event, handle || surface, { edge: handle?.dataset.edge })
})

window.quotaDeck.onAppearance(values => {
  if (state) state.appearance = values
  applyAppearance(values)
})
window.quotaDeck.subscribe(render)
window.quotaDeck.state().then(render)
setInterval(tick, 30000)

// smoke 探针：只回读汇总数字与 DOM 结构，状态里本来就没有 token 或正文。
window.quotaDeckProbe = () => {
  if (!state) return null
  const glm = state.providers?.glm
  const codex = state.providers?.codex
  return {
    demo: state.demo,
    locked: state.locked,
    intervalMinutes: state.intervalMinutes,
    fontSize: state.preferences?.fontSize ?? null,
    theme: document.body.dataset.theme,
    showMcp: state.preferences?.showMcp ?? null,
    codexDaily: state.preferences?.codexDaily ?? null,
    cardOpacity: state.preferences?.cardOpacity ?? null,
    visible: state.preferences?.visible ?? null,
    order: state.preferences?.order ?? null,
    collapsed: state.preferences?.collapsed ?? null,
    glm: {
      used: glm?.data?.tokenWindow?.usedPercent ?? null,
      level: glm?.data?.level ?? null,
      error: glm?.error || null
    },
    codex: {
      used: codex?.data?.windows?.[0]?.usedPercent ?? null,
      weekly: codex?.data?.windows?.[1]?.usedPercent ?? null,
      credits: codex?.data?.credits ?? null,
      planType: codex?.data?.planType ?? null,
      error: codex?.error || null
    },
    dom: {
      cardOrder: [...document.querySelectorAll('.provider-card')]
        .filter((node) => node.isConnected)
        .map((node) => node.dataset.provider),
      windowCount: document.querySelectorAll('.window').length,
      glmLines: document.querySelectorAll('.provider-card[data-provider="glm"] .quota-line').length,
      glmCollapsed:
        document.querySelector('.provider-card[data-provider="glm"]')?.dataset.collapsed ===
        'true',
      ghostBars: document.querySelectorAll('.bar-expected').length,
      ghostWidths: [...document.querySelectorAll('.bar-expected')].map((node) => node.style.width)
    }
  }
}
