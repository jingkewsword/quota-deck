// Reuse the checked-in Electron pages. Only the generated output gets IPC
// adapters. An upstream change to any of these contracts must fail the build.
import { copyFile, mkdir, readFile, writeFile } from 'node:fs/promises'
const base = new URL('../desktop/', import.meta.url)
const dist = new URL('./dist/', import.meta.url)
const read = async name => (await readFile(new URL(name, base),'utf8')).replaceAll('\r\n','\n')
const local = name => readFile(new URL('web/'+name,import.meta.url),'utf8')
const legacyWidget = !(await read('index.html')).includes('id="edge-tab"')
const put = (name,body) => writeFile(new URL(name,dist),body)
await mkdir(dist,{recursive:true})
for (const name of ['quota.css','settings.css','quota-format.js'])
  await copyFile(new URL(name,base),new URL(name,dist))
for (const name of ['bridge.js','controls.js','settings-bridge.js','rust.css','chart-view.js','dock-reveal.js','edge-power.js','edge-power.css','widget-layout.js','widget-layout.css','report.html','report.css','report.js'])
  await copyFile(new URL('web/'+name,import.meta.url),new URL(name,dist))
if (legacyWidget) await put('rust.css',await local('rust.css')+'\n'+await local('edge-tab.css'))
await copyFile(new URL('../assets/icon.png',import.meta.url),new URL('icon.png',dist))
const exportModule = (name,code) => {
  if (!code.includes('module.exports = ')) throw Error('Missing exports in '+name)
  return '(() => {\n'+code.replace('module.exports = ','window.'+name+' = ')+'\n})();\n'
}
let preferences=await read('preferences.cjs')
if (legacyWidget) {
  preferences=replace(preferences,'codexDaily: true,','codexDaily: true, showRemaining: false,')
  preferences=replace(preferences,"'predictRate', 'showLastWeek']","'predictRate', 'showLastWeek', 'showRemaining']")
}
// Only Electron still uses a persistent last-week toggle. The Tauri widget
// navigates with arrows and starts on the current week, including on upgrade.
preferences=replace(preferences,'    showLastWeek: false,\n','')
preferences=replace(preferences,", 'showLastWeek'",'')
await put('upstream.js',exportModule('QdPrefs',preferences)+exportModule('QdDemo',await read('demo.cjs')))
function replace(text,from,to) {
  if (!text.includes(from)) throw Error('Upstream integration point changed: '+from)
  return text.replaceAll(from,()=>to)
}
function section(text,start,end,to) {
  const a=text.indexOf(start), b=text.indexOf(end,a+start.length)
  if(a<0 || b<0) throw Error('Upstream integration point changed: '+start+' to '+end)
  return text.slice(0,a)+to+text.slice(b)
}
for (const page of ['index','settings']) {
  const widget=page==='index'
  const entry=widget?'renderer.js':'settings.js'
  // Both windows are covered by the stricter native Tauri CSP.
  let html=(await read(page+'.html')).replace(/\s*<meta http-equiv="Content-Security-Policy"[^>]*>/,'')
    .replace('../assets/icon.png','icon.png')
  html=replace(html,'</head>','  <link rel="stylesheet" href="rust.css">\n</head>')
  if(widget)html=replace(html,'</head>','  <link rel="stylesheet" href="widget-layout.css">\n  <link rel="stylesheet" href="edge-power.css">\n</head>')
  if(widget && legacyWidget) html=replace(html,'  <div id="tooltip"',await local('edge-tab.html')+'  <div id="tooltip"')
  const scripts=widget?['upstream.js','controls.js','bridge.js','chart-view.js','dock-reveal.js','edge-power.js','widget-layout.js',entry]:['settings-bridge.js',entry]
  await put(page+'.html',replace(html,'<script src="'+entry+'"></script>',scripts.map(s=>'<script src="'+s+'"></script>').join('\n')))
}
let renderer=await read('renderer.js')
const adapt=(from,to)=>{
  if(renderer.indexOf(from)!==renderer.lastIndexOf(from))
    throw Error('Ambiguous renderer hook: '+from)
  renderer=replace(renderer,from,to)
}
// The source pages may already include #18. Never install a second tab or event handler.
if (legacyWidget) {
  adapt('Math.round(window.usedPercent)', 'Math.round(displayPercent(window.usedPercent))')
  adapt('Math.round(win.usedPercent)', 'Math.round(displayPercent(win.usedPercent))')
  adapt('Math.min(100, Math.max(0, win.usedPercent))','displayPercent(win.usedPercent)')
  adapt('function renderFooter(now) {', "function renderFooter(now) {\n  if(state) { document.body.classList.toggle('show-remaining',prefs().showRemaining); updateEdgeTab(now) }")
  adapt('window.quotaDeck.subscribe(render)',await local('edge-tab.js')+'\nwindow.quotaDeck.subscribe(render)')
}
// The mini tab must not be drawn in the full-sized window during collapse.
adapt('window.quotaDeck.onDock(({ edge, folded, length }) => {',
      'window.quotaDeck.onDock(({ edge, folded, length, collapse }) => {')
adapt('  edgeTab.hidden = !folded', '  window.quotaDockTab(edge, folded, collapse)')
adapt("  const meter = edgeTab.querySelector('.edge-meter')", `  let edgeUsed = null
  const meter = edgeTab.querySelector('.edge-meter')`)
adapt('    percent = displayPercent(quota.usedPercent)', `    edgeUsed = Math.min(100, Math.max(0, quota.usedPercent))
    percent = displayPercent(quota.usedPercent)`)
adapt('  edgeTab.dataset.level = level', `  edgeTab.dataset.level = level
  edgeTab.dataset.reverse = String(state.edgeReverse === true)
  edgeTab.dataset.power = String(state.edgePower === true)
  if (state.edgePower) window.quotaPowerMeter(meter, edgeUsed)`)
adapt("  edgeTab.setAttribute('aria-label', label + ' ' + value + '，展开 Quota Deck')",
  `  const caption = label + ' ' + value + '，展开 Quota Deck'
  const credits = state.edgePower && visible.includes('codex') ? state.providers?.codex?.data : null
  window.quotaCreditTimer(edgeTab, credits, now, caption)`)
// Native moves can consume pointerup. Clear a stale gesture before the
// next press reaches a grip or the surface, even without an intervening move.
if (renderer.includes("['pointerup', 'pointercancel', 'lostpointercapture']"))
  adapt("['pointerup', 'pointercancel', 'lostpointercapture']", "['pointerup', 'pointercancel']")
// WebView2 may already have lost the active pointer. Window listeners
// still own movement and cleanup; capture is only an optimization.
adapt('  target.setPointerCapture(event.pointerId)\n  windowGesture = {', `  try { target.setPointerCapture(event.pointerId) } catch (error) {
    if (error?.name !== 'NotFoundError' && error?.name !== 'InvalidStateError') throw error
  }
  windowGesture = {
    pointerType: event.pointerType,`)
adapt("surface.addEventListener('pointerdown', (event) => {", `window.addEventListener('pointerdown', (event) => {
  const newMousePress = event.pointerType === 'mouse' && windowGesture?.pointerType === 'mouse'
  if (event.isPrimary && event.button === 0 && (newMousePress || windowGesture?.pointerId === event.pointerId))
    endWindowGesture()
}, true)
surface.addEventListener('pointerdown', (event) => {`)
// Daily overlays and the legacy history fallback both consume the same measured data.
renderer=replace(renderer,'format.dailyUsage(series.balance, series.start, series.end)','series.daily')
renderer=section(renderer,'    for (const reset of series.resets)', '  if (section.updateRecommendation || section.updateForecast)',
  '    window.quotaCharts.balanceEvents(plot, series, px, py, el)\n  }\n')
renderer=section(renderer,'  const showRecommendation =','  const dailyMode =',`  const showRecommendation = !series.lastWeek && !balance &&
    (codex ? series.guide.length > 1 : prefs().showRecommended && Boolean(series.recommended))
  const predict = showRecommendation && codex
  const guidePoints = now => {
    if (!showRecommendation || now < series.start || now >= (series.budget?.depletionAt ?? series.creditTarget ?? series.end)) return []
    if (codex) return series.guide
    return [[now,series.recommended[0]],[series.end,series.recommended[0]]]
  }
`)
// Daily packets and the final rush have nonuniform abscissae.
renderer=section(renderer,'      const index = (t - first)','      return format.formatDateTime(t)',`      const right = displayedPoints.findIndex(p => p[0] > t)
      const i = right < 0 ? displayedPoints.length - 2 : Math.max(0,right-1)
      const [a,x] = displayedPoints[i], [b,y] = displayedPoints[i+1]
      const rate = b > a ? x+(y-x)*(t-a)/(b-a) : y
`)
adapt("(series.rateProfile ? '' : '（均摊）')","(series.creditTarget ? '（券到期前）' : series.guide.length === 2 ? '（均摊）' : '')")
adapt("series.rateProfile ? '预测速率线 · 按历史同时段用量分配剩余额度'","series.budget?.depletionAt ? '预计耗尽 · ' + format.formatDateTime(series.budget.depletionAt) : series.creditTarget ? '消耗目标 · 重置券到期前' : series.guide.length > 2 ? '消耗目标 · 重置前'")
adapt("    svg.append(guide)\n    let displayedPoints", `    const band = series.budget && predict ? svgEl('path', '', {
      fill: '#dfad4d', 'fill-opacity': 0.08 + 0.16 * series.budget.pressure,
      'pointer-events': 'none', 'aria-hidden': 'true'
    }) : null
    if (band) {
      svg.append(band)
      caption.firstElementChild.textContent += ' · ' + (series.budget.depletionAt
        ? '预计 ' + format.formatDateTime(series.budget.depletionAt) + ' 耗尽'
        : (series.creditTarget ? '券到期前' : '重置前') + '用 ' + format.formatNumber(series.budget.remaining) + '%')
    }
    svg.append(guide)
    let displayedPoints`)
adapt("        guide.setAttribute('display', 'none')", "        band?.setAttribute('display', 'none')\n        guide.setAttribute('display', 'none')")
adapt("      guideHit.setAttribute('d', guide.getAttribute('d'))", `      if (band) {
        band.removeAttribute('display')
        band.setAttribute('d', guide.getAttribute('d') + ' L' + px(points.at(-1)[0]) + ' ' + py(0)
          + ' H' + px(points[0][0]) + ' Z')
      }
      guideHit.setAttribute('d', guide.getAttribute('d'))`)
adapt("      return format.formatDateTime(t) + ' · 预测速率 '", `      if (series.budget) return format.formatDateTime(t) + (series.budget.depletionAt ? ' · 预测 ' : ' · 建议 ') + format.formatNumber(rate)
        + '%/h · 均速 ' + format.formatNumber(series.budget.meanPerHour) + '%/h'
        + (series.budget.depletionAt ? '\\n预计 ' + format.formatDateTime(series.budget.depletionAt) + ' 耗尽' : '')
      return format.formatDateTime(t) + ' · 预测速率 '`)
adapt('series.forecastDurationMs','series.lookbackMs')
adapt('Number.isFinite(series.forecastRate)','series.projection != null')
renderer=section(renderer,'      const rate = series.forecastRate','      forecast.removeAttribute',`      const { start, end:endTime, remaining:endBalance, depleted:reachesZero } = series.projection
      const depletionTime = reachesZero ? endTime : null
      forecastStart = start
      forecastEnd = endTime
`)
adapt("forecast.setAttribute('d', 'M' + px(now)", "forecast.setAttribute('d', 'M' + px(forecastStart)")
// Keep the original page untouched. Fail the build when an upstream hook changes.
adapt('  updateCardBody(card, provider, now)', '  window.quotaLayout.summary(card, provider, now)\n  updateCardBody(card, provider, now)')
adapt('function renderFooter(now) {', 'function renderFooter(now) {\n  window.quotaLayout.render(state, now)')
adapt("  hideTooltip()\n  window.quotaDeck.openSettings()", "  hideTooltip()\n  window.quotaDeck.contextMenu()")
adapt("  const label = balance ? '余额' : '消耗'", "  const label = (balance ? '余额' : '消耗') + (series.calendar ? ' · 自然日' : '')")
adapt('  const dailyMode = balance || !codex', '  const dailyMode = series.coupon || balance || !codex')
adapt('  const max = balance ? 100 : runs.reduce', '  const peak = balance ? 100 : runs.reduce')
adapt('  const scale = ', '  const max = balance ? 100 : window.quotaCharts.axis(series,peak)\n  const scale = ')
// Keep the upstream measured paths. Draw gap boundaries separately so an
// isolated point between two gaps doesn't get two strokes down to zero.
renderer=section(renderer,'  if (!balance && runs.length > 1) {','  const path = []',`  if (!balance && runs.length > 1) {
    const d = window.quotaCharts.rateGapEdges(runs, px, py)
    if (d) svg.append(svgEl('path', 'chart-gap-edge', { d, 'vector-effect': 'non-scaling-stroke' }))
  }
`)
adapt("    svg.append(guide)\n    let displayedPoints", `    if (series.coupon && series.budget && initialGuide.length) {
      const mean = py(series.budget.meanPerHour)
      svg.append(svgEl('path','chart-credit-mean',{
        d:'M0 '+mean+' H'+px(initialGuide[0][0]), 'vector-effect':'non-scaling-stroke'
      }))
    }
    svg.append(guide)
    let displayedPoints`)
adapt("  section.append(caption, plot)", `  if (balance && series.coupon && section.updateForecast) {
    const end = series.projection
    const hint = (series.preliminary ? '初估' : '预计') + (end.depleted
      ? ' '+format.formatDateTime(end.end)+' 耗尽' : '券到期时剩 '+format.formatNumber(end.remaining)+'%')
    value.textContent = hint
    plot.addEventListener('pointerleave',()=>{value.textContent=hint})
  }
  if (!balance && series.coupon) window.quotaCharts.pace(caption,series,renderTime,
    prefs().tuning.gapFactor*state.intervalMinutes*60000)
  section.append(caption, plot)`)
adapt("    const [t, v] = runs[0][0]", `    const [t, v] = runs[0][0]
    const boundary = series.resets.some(event => event.t === t)
    if (!boundary && state.balanceBackfill && series.backfill && !series.lastWeek) {
      window.quotaCharts.origin(series, svg, svgEl, px, py, [t,v])
    } else if (!boundary)`)
adapt("      forecast.dataset.tooltip = reachesZero", "      forecast.dataset.tooltip = (series.preliminary ? '初估 · ' : '') + (reachesZero")
adapt("        : '预计重置时剩余 ' + format.formatNumber(endBalance) + '%' + basis",
      "        : (series.coupon ? '预计券到期时剩余 ' : '预计重置时剩余 ') + format.formatNumber(endBalance) + '%' + basis)")
adapt("    plot.append(el('span', 'chart-empty', empty))", "    if (!initialGuide.length) plot.append(el('span', 'chart-empty', empty))")
// With a scoped offline snapshot there is no live window block. Keep the
// local history entry point even if both optional plots are disabled.
adapt('        for (const series of state.charts || []) {', `        if (state.weeklyDepth > 0 && !state.charts?.some(series => series.lastWeek)) {
          body.append(window.quotaCharts.weekNav({}, {historyOnly:true}, state.weeklyDepth))
        }
        for (const series of state.charts || []) {`)
adapt('function windowBlock(win, now, options = {}) {', `function windowBlock(win, now, options = {}) {
  const weekNav = window.quotaCharts.weekNav(win, options, state.weeklyDepth, state.previewNextWeek)
  if (state.previewNextWeek && weekNav && options.codex) {
    const node = el('div', 'window window-next-week window-daily')
    node.dataset.resetAt = String(win.resetAt + win.periodMs)
    node.dataset.periodMs = String(win.periodMs)
    node.dataset.creditExpiries = JSON.stringify(options.credits > 0 ? options.creditExpiries : [])
    const head = el('div', 'window-head')
    head.append(weekNav, el('span', 'week-expiry-summary'))
    const row = el('div', 'bar-row')
    const bar = el('div', 'bar')
    bar.append(el('div', 'bar-seps'))
    row.append(bar, el('div', 'bar-resets'))
    node.append(head, row, el('div', 'bar-days'), el('div', 'window-meta'))
    updateWindowMeta(node, now)
    return node
  }`)
adapt("    el('span', 'window-label', win.label),", "    weekNav ?? el('span', 'window-label', win.label),")
adapt("node.append(el('div', 'window-label', win.label + ' · 上周'))",
      "node.append(weekNav ?? el('div', 'window-label', win.label + ' · 上周'))")
adapt('上周暂无记录', '该周暂无记录')
adapt('上周暂无连续有效采样', '该周暂无连续有效采样')
adapt("  const node = el('div', 'window')", `  const node = el('div', 'window')
  const expiry = window.quotaCharts.credit(win, options, now)
  const deadline = expiry && state.weeklyView === 'untilExpiry' ? expiry : null
  if (expiry) node.dataset.nextCredit = expiry
  if (deadline) {
    node.dataset.creditEnd = deadline
    options = {...options, series:window.quotaCharts.until(options.series,deadline)}
  }
  const hourly = options.codex && win.periodMs === 5 * 3600000
  if (hourly) node.dataset.hourly = '1'`)
adapt("daily: display.daily, chartKinds: display,",
      "daily: state.extraProviders?.find(item => item.id === id)?.dailyWindowIds?.includes(win.id), chartKinds: display,")
adapt("  const daily = options.daily === true && win.periodMs === 7 * format.DAY_MS",
      "  const daily = hourly || Boolean(deadline) || (options.daily === true && !options.series?.calendar && Boolean(win.resetAt) && win.periodMs === 7 * format.DAY_MS)")
adapt("  node.append(head)\n  addHistoryCharts", "  if (expiry) head.insertBefore(window.quotaCharts.switcher(state.weeklyView), head.lastChild)\n  node.append(head)\n  addHistoryCharts")
adapt("codex: true, daily: prefs().codexDaily, creditExpiries: expiries,",
      "codex: true, credits:data.credits, daily: prefs().codexDaily, creditExpiries: expiries,")
adapt("  const percent = format.expectedPercent(Number(node.dataset.resetAt), Number(node.dataset.periodMs), now)", `  const end = Number(node.dataset.creditEnd || node.dataset.resetAt)
  const start = Number(node.dataset.resetAt) - Number(node.dataset.periodMs)
  const percent = format.expectedPercent(end, end - start, now)`)
adapt("  const periodMs = Number(node.dataset.periodMs)\n  updateTimeProgress(node, now)\n  const start = resetAt - periodMs\n  const segments = format.daySegments(resetAt, periodMs)", `  const start = resetAt - Number(node.dataset.periodMs)
  const deadline = Number(node.dataset.creditEnd)
  const end = deadline || resetAt
  const periodMs = end - start
  const preview = node.classList.contains('window-next-week')
  if (!preview) updateTimeProgress(node, now)
  const segments = window.quotaCharts.ticks(end, periodMs, Boolean(deadline || node.dataset.hourly))`)
adapt("...format.inPeriodResets(expiries, resetAt, periodMs, now).map",
      "...(deadline ? [{percent:100, at:deadline}] : format.inPeriodResets(expiries, resetAt, periodMs, now)).map")
adapt("format.formatMonthDay(at)} 到期", "format.formatDateTime(at)} 到期")
adapt('marker.dataset.tooltip = `本周期内有重置券可用：',
      "marker.dataset.tooltip = preview ? '重置券 ' + format.formatDateTime(at) + ' 到期' : `本周期内有重置券可用：")
adapt("  // 倒计时居左、重置时间居右", `  if (preview) {
    node.querySelector('.week-expiry-summary').textContent = resets.childElementCount
      ? '重置券到期' : '暂无已知到期券'
    meta.replaceChildren(
      el('span', 'meta-countdown', format.formatDateTime(start) + ' 开始'),
      el('span', 'meta-reset-at', format.formatDateTime(end) + ' 结束')
    )
    return
  }
  // 倒计时居左、重置时间居右`)
adapt("    el('span', 'meta-reset-at', format.formatDateTime(resetAt))", "    el('span', 'meta-reset-at', deadline ? '券到期 '+format.formatDateTime(deadline) : format.formatDateTime(resetAt))")
adapt("  for (const node of cards.querySelectorAll('.window')) updateWindowMeta(node, now)", `  if ([...cards.querySelectorAll('[data-next-credit]')].some(n => now >= Number(n.dataset.nextCredit))) {
    render(state)
    return
  }
  for (const node of cards.querySelectorAll('.window')) updateWindowMeta(node, now)`)
// Let the real card follow the pointer. Animate siblings and the drop from their previous screen position.
adapt("  card.classList.remove('dragging')", `  const offset = card.getBoundingClientRect().top
  card.classList.remove('dragging')
  card.style.removeProperty('transform')
  window.quotaCharts.settle(card, offset)`)
adapt("  if (!direction) return\n  // 只比较", `  card.style.transform = 'translateY('+(event.clientY-reorder.startY+reorder.startTop-card.offsetTop)+'px)'
  if (!direction) return
  // 只比较`)
adapt("    cards.insertBefore(card, direction < 0 ? neighbor : neighbor.nextElementSibling)", `    cards.insertBefore(card, direction < 0 ? neighbor : neighbor.nextElementSibling)
    window.quotaCharts.settle(neighbor, rect.top)
    card.style.transform = 'translateY('+(event.clientY-reorder.startY+reorder.startTop-card.offsetTop)+'px)'`)
adapt("      card: section,\n      pointerId:", "      card: section, startY:event.clientY, startTop:section.offsetTop,\n      pointerId:")
adapt("label = provider.error ? '旧数据' : weekly ? '周' + metric : metric",
      "label = provider.error ? '旧数据' : weekly ? (state.edgePower && prefs().showRemaining ? '周余' : '周') : metric")
adapt("  node.dataset.level = format.levelForUsed(win.usedPercent)", `  node.dataset.level = format.levelForUsed(win.usedPercent)
  node.dataset.used = Number.isFinite(win.usedPercent) ? String(win.usedPercent) : ''`)
adapt("  if (percent === null) return\n  const width = percent + '%'", `  if (percent === null) return
  const row = node.querySelector('.bar-row')
  const caption = window.quotaCharts.progressTooltip(percent, node.dataset.used ? Number(node.dataset.used) : NaN)
  if (row && caption && row.dataset.tooltip !== caption) {
    row.dataset.tooltip = caption
    row.dataset.followPointer = 'true'
    row.tabIndex = 0
    row.setAttribute('aria-label', '额度与时间进度')
    if (tooltipTarget === row) {
      tooltip.textContent = caption
      positionTooltip(row)
    }
  }
  const width = percent + '%'`)
// Keep the painted bars behind the curves, but give each day one uninterrupted
// pointer target above them. Moves still bubble to the plot's time readout.
adapt("  if (dailyMode !== 'off') {", "  const dailyHits = []\n  if (dailyMode !== 'off') {")
adapt("      bar.dataset.tooltip = label\n      svg.append(bar)", `      bar.setAttribute('aria-hidden','true')
      svg.append(bar)
      const hit = svgEl('rect','chart-daily-hit',{
        ...window.quotaCharts.dayHoverRect(px(day.start),px(right),top),
        role:'img','aria-label':label
      })
      hit.dataset.tooltip = label
      dailyHits.push(hit)`)
adapt('svg.append(guideHit)', 'svg.append(guideHit)\n  svg.append(...dailyHits)')
adapt('let tooltipTarget = null', 'let tooltipTarget = null\nlet tooltipPoint = null')
adapt("  tooltipTarget = null\n  tooltip.hidden = true", "  tooltipTarget = null\n  tooltipPoint = null\n  tooltip.hidden = true")
adapt('function showTooltip(target) {','function showTooltip(target, point = null) {')
adapt('  tooltipTarget = target\n  tooltip.textContent', "  tooltipTarget = target\n  if (target.dataset.followPointer === 'true') tooltipPoint = point\n  tooltip.textContent")
adapt('  const above = anchor.top - height - 7','  const above = (tooltipPoint?.y ?? anchor.top) - height - 9')
adapt('const top = above >= 6 ? above : anchor.bottom + 7','const top = above >= 6 ? above : (tooltipPoint?.y ?? anchor.bottom) + 9')
adapt('innerWidth - width - 6, anchor.right - width','innerWidth - width - 6, tooltipPoint ? tooltipPoint.x + 10 : anchor.right - width')
adapt('if (target && !windowGesture && !reorder && !event.buttons) showTooltip(target)',
  "if (target && !windowGesture && !reorder && !event.buttons) {\n" +
  "      const point = event.type === 'pointerover' ? { x: event.clientX, y: event.clientY } : null\n" +
  "      showTooltip(target,point)\n    }")
adapt("for (const type of ['pointerout', 'focusout']) {",
  "surface.addEventListener('pointermove', event => {\n" +
  "  if (tooltipTarget?.dataset.followPointer !== 'true' || !tooltipTarget.contains(event.target) || event.buttons) return\n" +
  "  tooltipPoint = { x: event.clientX, y: event.clientY }\n" +
  "  positionTooltip(tooltipTarget)\n" +
  "})\nfor (const type of ['pointerout', 'focusout']) {")
await put('renderer.js',renderer)
let settings=await read('settings.js')
settings=replace(settings,"item.id === 'configure' || item.id === 'test'", "['configure','network','test'].includes(item.id)")
if(legacyWidget) settings=section(settings,'function rangeControl','function controls(',await local('settings-range.js')+'\n')
settings=replace(settings,'input.step = step','input.step = input === slider ? (spec.sliderStep ?? step) : step')
settings=replace(settings,'refreshButton.disabled = model.refreshing','refreshButton.disabled = !items.refresh.enabled')
settings=replace(settings,"mode.id === 'advanced' && mode.checked","['advanced','adaptive','daily'].includes(mode.id) && mode.checked")
settings=replace(settings,"parameters('消耗预测线', ['historyDays', 'sigmaMinutes', 'halfLifeDays'])",`
    const selected = modes.find(m=>m.checked).id
    const fields = selected === 'daily' ? ['historyDays'] : ['historyDays','sigmaMinutes','halfLifeDays']
    if (selected === 'adaptive') fields.push('deadlineMinutes')
    parameters('消耗预测线',fields)`)
settings=replace(settings,'  if (config) heading.append(action(config))',`  const toolbar = element('div', 'provider-toolbar')
  const buttons = element('div', 'actions')
  if (config) buttons.append(action(config))
  buttons.append(action(items.addSource, '＋ 新增供应商'))
  toolbar.append(element('h2', '', '自定义供应商'), buttons)
  content.append(toolbar)`)
settings=replace(settings,"refresh.querySelector('.row').append(refreshButton)", "refresh.previousElementSibling.append(refreshButton)")
settings=replace(settings,"  actions.append(action(items.hide)", "  actions.append(action(items.inherit), action(items.hide)")
await put('settings.js',settings)
