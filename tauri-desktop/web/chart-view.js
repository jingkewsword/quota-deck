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
    // Keep reset-based suggestions intact but do not label them as a coupon budget.
    if (end !== series.creditTarget) visible.budget = null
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
      target.textContent = '目标均速 ' + series.budget.meanPerHour.toFixed(1)
      title.append(target)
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
    // Keep the painted column unchanged; make even tiny samples easy to hover.
    const y = Math.min(top, 65)
    return { x, y, width: Math.max(0, right - x), height: 97 - y }
  }

  return {credit,until,axis,ticks,switcher,pace,origin,settle,progressTooltip,dayHoverRect}
})()
