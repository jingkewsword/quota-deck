'use strict'

// The Rust snapshot is immutable. All geometry below belongs to the display.
window.quotaCharts = (() => {
  const hour = 3600000, week = 168 * hour
  const scales = new Map()
  const format = window.QuotaFormat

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

  function until(series, end) {
    if (!series || !end || series.lastWeek || end >= series.end || end <= series.start) return series
    const visible = { ...series, naturalEnd:series.end, end, coupon:true, daily:[], guide:clipGuide(series.guide, end) }
    // The displayed range may be shorter than the budget's own deadline.
    if (end !== (series.budget?.adviceDeadlineAt ?? series.creditTarget) && !(series.budget?.depletionAt <= end)) visible.budget = null
    const f = series.projection
    if (f && f.end > end) {
      visible.projection = { ...f, end, depleted:false,
        remaining:Math.min(100, f.remaining + (f.end - end) * series.forecastRate / hour) }
    }
    return visible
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

  function weekNav(win, options, depth, preview = false) {
    const series = options.series
    const weekly = options.codex && win.periodMs === week && Number.isFinite(win.resetAt)
    if (!weekly && !options.historyOnly && !(series?.lastWeek && Number.isInteger(series.weekOffset))) return null
    const offset = preview && weekly ? -1 : series?.weekOffset ?? 0
    const nav = document.createElement('span')
    nav.className = 'week-nav window-label'
    nav.setAttribute('role', 'group')
    nav.setAttribute('aria-label', '切换额度周次')
    function arrow(delta, label, disabled) {
      const button = document.createElement('button')
      button.type = 'button'
      button.className = delta > 0 ? 'week-older' : 'week-newer'
      button.disabled = disabled
      button.setAttribute('aria-label', label)
      if (!disabled) button.dataset.tooltip = label
      button.addEventListener('click', () => window.quotaDeck.stepWeek(delta))
      return button
    }
    const label = !weekly ? (offset ? format.formatMonthDay(series.start) + ' 起' : '最近记录周') :
      offset === -1 ? '下周' : offset === 0 ? '本周' : offset === 1 ? '上周' : offset + ' 周前'
    nav.append(
      arrow(1, offset === -1 ? '返回本周' : '查看前一周', offset >= depth),
      label,
      arrow(-1, !weekly ? '查看后一周' : offset === 1 ? '返回本周' : offset === 0 ? '查看下周' : '查看后一周',
        offset === -1 || (!weekly && offset === 0))
    )
    return nav
  }

  function switcher(selected) {
    const group = document.createElement('div')
    group.className = 'week-switch'
    group.setAttribute('role','group')
    group.setAttribute('aria-label','周额度时间范围')
    for (const [key, label] of [['week','整周'],['untilExpiry','券前']]) {
      const button = document.createElement('button')
      button.type = 'button'
      button.textContent = label
      button.setAttribute('aria-pressed', String(selected === key))
      button.addEventListener('click', () => {
        if (selected === key) return
        window.quotaDeck.weeklyView(key)
        if (button.matches(':focus-visible')) document.querySelector('.week-switch [aria-pressed=true]')?.focus()
      })
      group.append(button)
    }
    return group
  }

  function pace(caption, series, now, freshness) {
    const latest = series.rate.at(-1)?.at(-1)
    const live = latest && now >= latest[0] && now - latest[0] <= freshness
    const title = caption.firstElementChild
    title.className = 'actual-pace'
    title.textContent = '实测 ' + (live ? latest[1].toFixed(1) : '—')
    if (series.budget) {
      const target = document.createElement('span')
      target.className = 'target-pace'
      target.textContent = (series.budget.adviceActive ? '建议均速 ' : '预测均速 ') + series.budget.meanPerHour.toFixed(1)
      title.append(target)
      if (series.budget.depletionAt) {
        const end = document.createElement('span')
        end.className = 'target-pace'
        end.textContent = '预计 ' + format.formatDateTime(series.budget.depletionAt) + ' 耗尽'
        title.append(end)
      }
    }
  }

  function origin(series, svg, make, px, py, first) {
    const [t,v] = first
    const [x] = series.backfill
    const start = series.start + x * ((series.naturalEnd ?? series.end) - series.start)
    const left = Math.min(px(t), Math.max(0, px(start)))
    const top = py(100), bottom = py(0)
    const stroke = { 'vector-effect':'non-scaling-stroke' }
    const initial = 'M0 ' + bottom + ' V' + top + ' H' + left
    const estimate = 'M' + left + ' ' + top + ' L' + px(t) + ' ' + py(v)
    svg.append(make('path','chart-area',{d:initial+' V'+bottom+' Z'}),
      make('path','chart-start',{...stroke,d:initial,fill:'none'}),
      make('path','chart-gap-area',{d:estimate+' V'+bottom+' H'+left+' Z'}),
      make('path','chart-gap-line chart-backfill',{...stroke,d:estimate}))
  }

  const animations = new WeakMap()
  function settle(card, top) {
    animations.get(card)?.cancel()
    const dy = top - card.getBoundingClientRect().top
    if (Math.abs(dy) < 1 || matchMedia('(prefers-reduced-motion: reduce)').matches) return
    animations.set(card,card.animate([{transform:'translateY('+dy+'px)'},{transform:'translateY(0)'}],
      {duration:180,easing:'cubic-bezier(.22,.75,.25,1)'}))
  }
  function progressTooltip(elapsed, used) {
    if (!Number.isFinite(elapsed) || !Number.isFinite(used)) return ''
    const time = Math.round(elapsed)
    const actual = Math.round(used)
    const delta = actual - time
    const pace = delta === 0 ? '与时间进度持平' :
      (delta > 0 ? '领先 ' : '落后 ') + Math.abs(delta) + '%'
    return '时间进度 ' + time + '%（' + pace + '）'
  }

  function dayHoverRect(x, right, top) {
    // Include the top stroke without widening the date interval.
    const y = Math.max(0, top - 2)
    return { x, y, width: Math.max(0, right - x), height: 97 - y }
  }

  function balanceEvents(plot, series, px, py, el) {
    const labels = {scheduled:'周期重置', earlyCycle:'提前进入新周期', newCycle:'进入新周期',
      inCycleReset:'周期内重置', restored:'提前恢复满额', rise:'额度回升'}
    const confirmed = new Map()
    for (const {kind, t, endedAt, plotAt = t} of series.cycleMarkers || []) {
      if (plotAt < series.start || plotAt > series.end) continue
      const label = {cycleEnded:'旧周期结束', cycleStarted:'新周期开始',
        cycleHandoff:'旧周期结束／新周期开始', cycleStartedEarly:'周期内重置／新周期开始'}[kind]
      if (!label) continue
      const marker = confirmed.get(t) || {plotAt, endedAt, labels:[]}
      if (!marker.labels.includes(label)) marker.labels.push(label)
      confirmed.set(t, marker)
    }
    for (const [t, {plotAt, endedAt, labels}] of confirmed) {
      // A boundary is not a balance sample. Keep it at the axis edge.
      const marker = el('span', 'chart-reset')
      marker.style.left = (px(plotAt) / 10) + '%'
      marker.style.top = '0%'
      marker.style.height = '0%'
      marker.classList.add('event-cycle')
      const stamp = format.formatDateTime
      const precise = time => stamp(time) + ':' +
        String(new Date(time).getSeconds()).padStart(2, '0') + '.' +
        String(new Date(time).getMilliseconds()).padStart(3, '0')
      marker.dataset.tooltip = endedAt !== undefined && endedAt !== t
        ? precise(endedAt) + ' · 旧周期结束\n' + precise(t) + ' · 新周期开始'
        : stamp(t) + ' · ' + labels.join('／')
      marker.setAttribute('aria-label', marker.dataset.tooltip)
      marker.setAttribute('role', 'img')
      marker.tabIndex = 0
      plot.append(marker)
    }
    for (const event of series.resets) {
      const {kind, t, fromTime, from, to, gap, due} = event
      if (t < series.start || t > series.end) continue
      const delta = to - from
      const marker = el('span', 'chart-reset')
      marker.style.left = (px(t) / 10) + '%'
      marker.style.top = py(to) + '%'
      // Never draw a measured slope or vertical gain across missing observations.
      marker.style.height = (gap ? 0 : Math.max(0, py(from) - py(to))) + '%'
      if (gap) marker.classList.add('event-gap')
      if (kind === 'rise' && delta <= 1) marker.classList.add('event-small')
      const stamp = format.formatDateTime
      const when = gap ? stamp(fromTime) + ' 至 ' + stamp(t) + ' 期间缺测' : stamp(t) + ' 观测到' + labels[kind]
      const detail = gap ? labels[kind] + ' · ' : ''
      const change = delta <= 0 ? '' : delta < 0.01 ? '（回升不足 0.01 个百分点）' :
        '（+' + format.formatNumber(delta) + ' 个百分点）'
      const schedule = kind === 'scheduled' ? '\n原定重置时间 ' + stamp(due) : ''
      marker.dataset.tooltip = when + '\n' + detail + format.formatNumber(from) + '% → ' +
        format.formatNumber(to) + '%' + change + schedule
      marker.setAttribute('aria-label', marker.dataset.tooltip)
      marker.setAttribute('role', 'img')
      marker.tabIndex = 0
      plot.append(marker)
    }
  }

  function rateGapEdges(runs, px, py) {
    const edges = []
    const edge = ([t, v]) => edges.push('M' + px(t) + ' ' + py(v) + ' V' + py(0))
    for (let i = 0; i < runs.length; i++) {
      const run = runs[i]
      // A single measured rate has no duration. Its dot is the entire run.
      if (run.length < 2) continue
      if (i > 0) edge(run[0])
      if (i < runs.length - 1) edge(run.at(-1))
    }
    return edges.join(' ')
  }

  return {credit,until,axis,ticks,weekNav,switcher,pace,origin,settle,progressTooltip,dayHoverRect,balanceEvents,rateGapEdges}
})()
