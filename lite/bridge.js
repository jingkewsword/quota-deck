'use strict'

;(() => {
  const invoke = window.__TAURI__?.core?.invoke
  const currentWindow = window.__TAURI__?.window?.getCurrentWindow()
  const directions = {n: 'North', s: 'South', e: 'East', w: 'West', ne: 'NorthEast', nw: 'NorthWest', se: 'SouthEast', sw: 'SouthWest'}
  const listeners = new Set()
  const intervalMinutes = 5
  const state = {
    demo: true, locked: false, intervalMinutes, refreshing: false,
    preferences: {
      visible: ['codex'], order: ['codex'], collapsed: { codex: false },
      codexDaily: true, fontSize: 'medium', cardOpacity: 'medium', showMcp: false
    },
    providers: { codex: { data: null, error: null } },
  }
  let timer
  let pendingMove = false
  const demo = now => ({
    planType: 'plus', credits: 2,
    windows: [
      { id: 'primary_window', label: '5h 窗口', usedPercent: 22, resetAt: now + 10800000, periodMs: 18000000 },
      { id: 'secondary_window', label: '周窗口', usedPercent: 38, resetAt: now + 259200000, periodMs: 604800000 }
    ],
  })
  state.providers.codex = { data: demo(Date.now()), dataAt: Date.now(), error: null }

  function emit() {
    // Renderer can update a local collapse state; don't let it mutate bridge state.
    for (const fn of listeners) fn(structuredClone(state))
  }

  async function refresh() {
    if (state.refreshing) return
    clearTimeout(timer)
    state.refreshing = true
    state.nextRefreshAt = null
    emit()
    try {
      const data = state.demo ? demo(Date.now()) : await invoke('read_quota')
      const now = Date.now()
      state.fetchedAt = now
      state.providers.codex = { data, dataAt: now, error: null }
    } catch (err) {
      // Do not keep a previous account sample if login changed.
      state.fetchedAt = null
      state.providers.codex = { data: null, error: typeof err === 'string' ? err : '额度查询失败' }
    } finally {
      state.refreshing = false
      if (!state.demo) {
        state.nextRefreshAt = Date.now() + intervalMinutes * 60000
        timer = setTimeout(refresh, intervalMinutes * 60000)
      }
      emit()
    }
  }

  const controls = document.createElement('button')
  controls.type = 'button'
  controls.className = 'footer-button lite-connect'
  controls.textContent = '连接 Codex'
  controls.disabled = !invoke
  controls.addEventListener('click', () => {
    if (state.refreshing) return
    state.demo = !state.demo
    controls.textContent = state.demo ? '连接 Codex' : '回到演示'
    state.fetchedAt = null
    state.providers.codex = { data: null, error: null }
    void refresh()
  })
  const close = document.createElement('button')
  close.type = 'button'
  close.className = 'footer-button'
  close.setAttribute('aria-label', '关闭挂件')
  close.dataset.tooltip = '关闭挂件'
  close.textContent = '×'
  close.hidden = !currentWindow
  close.addEventListener('click', () => void currentWindow?.close().catch(() => {}))
  const actions = document.querySelector('.footer-actions')
  actions.prepend(controls)
  actions.append(close)
  const doWindow = fn => {
    if (!state.locked && currentWindow) void fn(currentWindow).catch(() => {})
  }

  // Match the existing renderer API so no layout/chart code needs a forked copy.
  window.quotaDeck = {
    state: async () => structuredClone(state),
    subscribe: (fn) => { listeners.add(fn); return () => listeners.delete(fn) },
    lock: enabled => { state.locked = enabled === true; emit() },
    refresh,
    preferences: update => {
      if (typeof update?.collapsed?.codex === 'boolean')
        state.preferences.collapsed.codex = update.collapsed.codex
      emit()
    },
    moveStart: () => { pendingMove = true },
    resizeStart: edge => {
      if (Object.hasOwn(directions, edge)) doWindow(w => w.startResizeDragging(directions[edge]))
    },
    menu: () => controls.focus(),
    gestureStep() {
      if (!pendingMove) return
      pendingMove = false
      doWindow(w => w.startDragging())
    },
    gestureEnd() { pendingMove = false },
  }
})()
