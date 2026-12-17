// Adapted from hanekit's upstream #18. Included only with pre-docking Electron pages.
const edgeTab = document.querySelector('#edge-tab')
function displayPercent(usedPercent) {
  const used = Math.min(100, Math.max(0, usedPercent))
  return prefs().showRemaining ? 100 - used : used
}

function updateEdgeTab(now = Date.now()) {
  if (!state || edgeTab.hidden) return
  const visible = prefs().order.filter(id => prefs().visible.includes(id))
  const ids = visible.includes('codex') ? ['codex', ...visible.filter(id => id !== 'codex')] : visible
  let label = '额度'
  let value = '—'
  let percent = 0
  let level = 'unknown'
  const meter = edgeTab.querySelector('.edge-meter')
  meter.replaceChildren()
  for (const id of ids) {
    const provider = state.providers?.[id]
    const data = provider?.data
    const weekly = data?.weeklyWindow ?? data?.windows?.find(win => win.periodMs === 7 * format.DAY_MS)
    const quota = weekly ?? data?.tokenWindow ?? data?.windows?.[0]
    if (!Number.isFinite(quota?.usedPercent)) continue
    percent = displayPercent(quota.usedPercent)
    level = format.levelForUsed(quota.usedPercent)
    const metric = prefs().showRemaining ? '余量' : '用量'
    label = provider.error ? '旧数据' : weekly ? '周' + metric : metric
    value = Math.round(percent) + '%'
    const { resetAt, periodMs } = quota
    const elapsed = format.expectedPercent(resetAt, periodMs, now)
    if (elapsed != null) {
      if (periodMs === 7 * format.DAY_MS) {
        for (const { end } of format.daySegments(resetAt, periodMs).slice(0, -1)) {
          const mark = el('span', 'edge-day')
          mark.style.left = format.expectedPercent(resetAt, periodMs, end) + '%'
          meter.append(mark)
        }
      }
      const cursor = el('span', 'edge-now')
      cursor.style.left = elapsed + '%'
      meter.append(cursor)
    }
    break
  }
  edgeTab.querySelector('.edge-label').textContent = label
  edgeTab.querySelector('.edge-value').textContent = value
  edgeTab.dataset.level = level
  edgeTab.style.setProperty('--edge-percent', percent + '%')
  edgeTab.setAttribute('aria-label', label + ' ' + value + '，展开 Quota Deck')
}

edgeTab.addEventListener('click', () => window.quotaDeck.expandDock())
window.quotaDeck.onDock(({ edge, folded, length }) => {
  edgeTab.style.setProperty('--edge-length', length + 'px')
  hideTooltip()
  if (edge) document.body.dataset.dock = edge
  else delete document.body.dataset.dock
  document.body.classList.toggle('folded', folded)
  surface.inert = folded
  edgeTab.hidden = !folded
  if (folded) updateEdgeTab()
  else tick()
  if (windowGesture) endWindowGesture()
})
