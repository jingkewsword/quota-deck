import { copyFile, mkdir, readFile, writeFile } from 'node:fs/promises'
const base = new URL('../desktop/', import.meta.url)
const dist = new URL('./dist/', import.meta.url)
const read = name => readFile(new URL(name, base), 'utf8')
await mkdir(dist, { recursive: true })
for (const name of ['quota-format.js', 'quota.css'])
  await copyFile(new URL(name, base), new URL(name, dist))
for (const name of ['bridge.js', 'rust.css'])
  await copyFile(new URL('web/' + name, import.meta.url), new URL(name, dist))
const prefs = await read('preferences.cjs')
const demo = await read('demo.cjs')
// Only adapt the generated renderer. Fail the build if the upstream hooks move.
// Native chart points are [epoch ms, percentage points/hour], not evenly spaced.
let renderer = (await read('renderer.js')).replaceAll('\r\n', '\n')
function adapt(before, after) {
  if (!renderer.includes(before)) throw Error('Upstream renderer changed: ' + before)
  renderer = renderer.replaceAll(before, () => after)
}
adapt('format.dailyUsage(series.balance, series.start, series.end)', 'series.daily')
adapt('const predict = showRecommendation && prefs().predictRate',
      'const predict = showRecommendation && codex')
adapt('&& Boolean(latestBalance)', '&& (codex ? series.guide.length > 1 : Boolean(latestBalance))')
adapt(`    const rate = recommendation(now)
    if (rate == null) return []
    return predict ? format.predictedRates(series.rateProfile, now, series.end, latestBalance[1])
      : [[now, rate], [series.end, rate]]`, `    if (predict) return now < series.end ? series.guide : []
    const rate = recommendation(now)
    return rate == null ? [] : [[now, rate], [series.end, rate]]`)
adapt("const first = displayedPoints[0][0]", "const right = displayedPoints.findIndex(p => p[0] >= t)")
adapt("const last = displayedPoints.at(-1)[0]", "const i0 = right < 0 ? displayedPoints.length - 2 : Math.max(0, right - 1)")
adapt("const index = Math.max(0, Math.min(1, (t - first) / (last - first))) * (displayedPoints.length - 1)",
      "const index = i0 + Math.max(0, Math.min(1, (t - displayedPoints[i0][0]) / Math.max(1, displayedPoints[i0+1][0] - displayedPoints[i0][0])))")
adapt("series.rateProfile ?", "series.guide.length > 2 ?")
adapt("（根据 24 小时用量估计）'", "' + (series.preliminary ? '（初估）' : '')")
await writeFile(new URL('renderer.js', dist), renderer)
const exportModule = (name, code) => {
  if (!code.includes('module.exports = ')) throw Error('Missing exports in ' + name)
  return '(() => {\n' + code.replace('module.exports = ', 'window.' + name + ' = ') + '\n})();\n'
}
await writeFile(new URL('upstream.js', dist), exportModule('QdPrefs', prefs) + exportModule('QdDemo', demo))
let html = await read('index.html')
if (!html.includes('<script src="renderer.js"></script>') || !html.includes('</head>')) throw Error('Upstream widget entry changed')
html = html.replace(/\s*<meta http-equiv="Content-Security-Policy"[^>]*>/, '')
  .replace('</head>', '  <link rel="stylesheet" href="rust.css">\n</head>')
  .replace('<script src="renderer.js">', '<script src="upstream.js"></script>\n  <script src="bridge.js"></script>\n  <script src="renderer.js">')
await writeFile(new URL('index.html', dist), html)
