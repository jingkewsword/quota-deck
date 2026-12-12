// Reuse the checked-in Electron pages. Only the generated output gets IPC
// adapters. An upstream change to any of these contracts must fail the build.
import { copyFile, mkdir, readFile, writeFile } from 'node:fs/promises'
const base = new URL('../desktop/', import.meta.url)
const dist = new URL('./dist/', import.meta.url)
const read = async name => (await readFile(new URL(name, base),'utf8')).replaceAll('\r\n','\n')
const put = (name,body) => writeFile(new URL(name,dist),body)
await mkdir(dist,{recursive:true})
for (const name of ['quota.css','settings.css','quota-format.js'])
  await copyFile(new URL(name,base),new URL(name,dist))
for (const name of ['bridge.js','controls.js','settings-bridge.js','rust.css'])
  await copyFile(new URL('web/'+name,import.meta.url),new URL(name,dist))
await copyFile(new URL('../assets/icon.png',import.meta.url),new URL('icon.png',dist))
const exportModule = (name,code) => {
  if (!code.includes('module.exports = ')) throw Error('Missing exports in '+name)
  return '(() => {\n'+code.replace('module.exports = ','window.'+name+' = ')+'\n})();\n'
}
await put('upstream.js',exportModule('QdPrefs',await read('preferences.cjs'))+exportModule('QdDemo',await read('demo.cjs')))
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
  const scripts=widget?['upstream.js','controls.js','bridge.js',entry]:['settings-bridge.js',entry]
  await put(page+'.html',replace(html,'<script src="'+entry+'"></script>',scripts.map(s=>'<script src="'+s+'"></script>').join('\n')))
}
let renderer=await read('renderer.js')
const adapt=(from,to)=>{ renderer=replace(renderer,from,to) }
adapt('format.dailyUsage(series.balance, series.start, series.end)','series.daily')
renderer=section(renderer,'  const showRecommendation =','  const dailyMode =',`  const showRecommendation = !series.lastWeek && !balance &&
    (codex ? series.guide.length > 1 : prefs().showRecommended && Boolean(series.recommended))
  const predict = showRecommendation && codex
  const guidePoints = now => {
    if (!showRecommendation || now < series.start || now >= (series.creditTarget ?? series.end)) return []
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
adapt("series.rateProfile ? '预测速率线 · 按历史同时段用量分配剩余额度'","series.creditTarget ? '消耗目标 · 重置券到期前' : series.guide.length > 2 ? '消耗目标 · 重置前'")
adapt("    svg.append(guide)\n    let displayedPoints", `    const band = series.budget && predict ? svgEl('path', '', {
      fill: '#dfad4d', 'fill-opacity': 0.08 + 0.16 * series.budget.pressure,
      'pointer-events': 'none', 'aria-hidden': 'true'
    }) : null
    if (band) {
      svg.append(band)
      const target = series.creditTarget ? '券到期前' : '重置前'
      caption.firstElementChild.textContent += ' · ' + target + '用 ' + format.formatNumber(series.budget.remaining) + '%'
    }
    svg.append(guide)
    let displayedPoints`)
adapt("        guide.setAttribute('display', 'none')", "        band?.setAttribute('display', 'none')\n        guide.setAttribute('display', 'none')")
adapt("      guideHit.removeAttribute('display')", `      if (band) {
        band.removeAttribute('display')
        band.setAttribute('d', guide.getAttribute('d') + ' L' + px(points.at(-1)[0]) + ' ' + py(0)
          + ' H' + px(points[0][0]) + ' Z')
      }
      guideHit.removeAttribute('display')`)
adapt("      return format.formatDateTime(t) + ' · 预测速率 '", `      if (series.budget) return format.formatDateTime(t) + ' · 建议 ' + format.formatNumber(rate)
        + '%/h · 均速 ' + format.formatNumber(series.budget.meanPerHour) + '%/h'
      return format.formatDateTime(t) + ' · 预测速率 '`)
adapt('series.forecastDurationMs','series.lookbackMs')
adapt('Number.isFinite(series.forecastRate)','series.projection != null')
renderer=section(renderer,'      const rate = series.forecastRate','      forecast.removeAttribute',`      const { start, end:endTime, remaining:endBalance, depleted:reachesZero } = series.projection
      const depletionTime = reachesZero ? endTime : null
      forecastStart = start
      forecastEnd = endTime
`)
adapt("forecast.setAttribute('d', 'M' + px(now)", "forecast.setAttribute('d', 'M' + px(forecastStart)")
await put('renderer.js',renderer)
let settings=await read('settings.js')
settings=replace(settings,"mode.id === 'advanced' && mode.checked","['advanced','adaptive','daily'].includes(mode.id) && mode.checked")
settings=replace(settings,"parameters('消耗预测线', ['historyDays', 'sigmaMinutes', 'halfLifeDays'])",`
    const selected = modes.find(m=>m.checked).id
    const fields = selected === 'daily' ? ['historyDays'] : ['historyDays','sigmaMinutes','halfLifeDays']
    if (selected === 'adaptive') fields.push('deadlineMinutes')
    parameters('消耗预测线',fields)`)
settings=replace(settings,'  const extras = items.extra',`  const add = group('自定义供应商')
  add.append(action(items.addSource))
  const extras = items.extra`)
settings=replace(settings,"  actions.append(action(items.hide)", "  actions.append(action(items.inherit), action(items.hide)")
await put('settings.js',settings)
