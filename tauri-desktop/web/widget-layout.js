'use strict'

;(() => {
  const surface = document.querySelector('#surface')
  const cards = document.querySelector('#cards')
  const footer = document.querySelector('#footer')
  const notice = document.querySelector('.rust-history-note')
  const invoke = window.__TAURI__?.core?.invoke
  let previousHeight, previousWidth, scheduled = false, waitingForData = true
  let chartSize, chartFit = false, attempts = 0, request = 0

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
    if (notice) total += notice.getBoundingClientRect().height
    return Math.ceil(total) + 2
  }

  function scheduleFit() {
    if (scheduled || !invoke) return
    scheduled = true
    requestAnimationFrame(() => {
      scheduled = false
      if (surface.inert || document.body.dataset?.dock || waitingForData || !window.innerWidth || !window.innerHeight) return
      const scale = window.devicePixelRatio
      const height = Math.ceil(contentHeight() * scale)
      const viewportWidth = Math.round(window.innerWidth * scale)
      const viewportHeight = Math.round(window.innerHeight * scale)
      const widthChanged = previousWidth !== undefined && previousWidth !== viewportWidth
      const changed = previousHeight !== height
      previousHeight = height
      previousWidth = viewportWidth
      // Remember measurements even while locked or dragging. A refresh, hover,
      // or unlock must not undo a user's resize when content stayed the same.
      if (document.body.classList.contains('gesture-active') || cards.querySelector('.dragging')) return
      if (!chartFit && (!changed || widthChanged || document.body.classList.contains('locked'))) return
      const explicit = chartFit
      chartFit = false
      const serial = ++request
      void invoke('fit_widget_height', { height, viewportWidth, viewportHeight }).then(accepted => {
        // A stale viewport is not a successful fit; measure the latest frame
        // again, without letting obsolete replies overwrite newer requests.
        if (accepted !== false || serial !== request || (explicit && attempts >= 2)) return
        if (explicit) { chartFit = true; attempts++ }
        else return
        scheduleFit()
      }).catch(error => console.warn('窗口高度调整失败', error))
    })
  }

  const observer = new ResizeObserver(scheduleFit)
  observer.observe(footer)
  if (notice) observer.observe(notice)
  new MutationObserver(records => {
    for (const record of records) {
      for (const card of record.removedNodes) observer.unobserve(card)
      for (const card of record.addedNodes) observer.observe(card)
    }
    scheduleFit()
  }).observe(cards, { childList: true })

  // The renderer already colors valid percentages at 75% and 90%.
  function summary(card, provider) {
    if (card.dataset.collapsed !== 'true') return
    const label = card.querySelector('.head-summary')
    if (label.dataset.level) return
    if (provider?.error) {
      label.textContent = '离线'
      label.dataset.level = 'offline'
    } else {
      label.textContent = '暂无额度'
    }
  }

  // Called from the existing footer clock as well as full renders, so the
  // warning can appear and expire without making another provider request.
  function render(state, now) {
    if (!state) return
    const nextChartSize = (state.preferences?.balanceChart ?? 'off') + '/' + (state.preferences?.rateChart ?? 'off')
    if (chartSize !== undefined && chartSize !== nextChartSize) { chartFit = true; attempts = 0; request++ }
    chartSize = nextChartSize
    // The first paint contains only placeholders. Leave the restored window
    // intact until live readings or the explicit smoke fixture have rendered.
    waitingForData = state.refreshing || state.chartSizingPending || (state.disconnected && !state.demo)
    document.body.classList.toggle('floating-footer', state.floatingFooter !== false)
    const label = cards.querySelector('[data-provider="codex"] .head-summary')
    if (label) {
      const data = state.providers?.codex?.data
      const warning = state.preferences.collapsed.codex && data?.credits > 0 &&
        data.creditExpiries?.some(time => Number.isFinite(time) && time > now && time - now <= 86400000)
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
  }

  window.quotaLayout = { render, summary }
})()
