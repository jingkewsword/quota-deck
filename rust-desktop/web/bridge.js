'use strict'

;(() => {
  const invoke = window.__TAURI__?.core?.invoke
  const appWindow = window.__TAURI__?.window?.getCurrentWindow()
  const directions = { n:'North', s:'South', w:'West', e:'East', ne:'NorthEast', nw:'NorthWest', se:'SouthEast', sw:'SouthWest' }
  const listeners = new Set()
  const { normalizePreferences, applyPreferencesPatch } = window.QdPrefs
  const { samplesFrom, buildSeries } = window.QdHistory
  const dark = matchMedia('(prefers-color-scheme: dark)')
  const storeKey = 'quota-deck-rust-display-v1'
  let saved = {}
  try { saved = JSON.parse(localStorage.getItem(storeKey)) || {} } catch {}
  const state = {
    demo:true, refreshing:false, locked: saved.locked === true, alwaysOnTop: saved.alwaysOnTop !== false,
    intervalMinutes: Number.isInteger(saved.intervalMinutes) ? Math.max(1, Math.min(60, saved.intervalMinutes)) : 5,
    preferences: normalizePreferences(saved.preferences), providers:window.QdDemo.demoQuota(),
    fetchedAt: Date.now(), nextRefreshAt: null, charts: [], extraCharts: {}, extraProviders: [], historyNotice:null,
  }
  let timer, pendingMove = false, samples = []
  const button = (text, label, fn) => {
    const b=document.createElement('button')
    b.type='button'
    b.className='footer-button'
    b.textContent=text
    b.setAttribute('aria-label',label)
    b.dataset.tooltip=label
    b.addEventListener('click',fn)
    return b
  }
  const footer = document.querySelector('.footer-actions')
  const live = button('连接', '读取本机 Codex 与环境变量中的 GLM 配额', async () => {
    if (state.refreshing || !invoke) return
    state.demo = !state.demo
    live.textContent = state.demo ? '连接' : '演示'
    samples = []
    state.providers = {}
    state.historyNotice = null
    state.fetchedAt = null
    await refresh()
  })
  live.disabled = !invoke
  footer.prepend(live)
  const panel = document.createElement('dialog')
  panel.setAttribute('aria-label','配额面板设置')
  document.body.append(panel)
  footer.append(button('⚙','显示设置',()=>showSettings()),button('×','关闭面板',()=>doWindow(w=>w.close(),false)))
  const note=document.createElement('div')
  note.className='rust-history-note'
  note.setAttribute('role','status')
  document.getElementById('surface').append(note)
  function persisted() {
    try { localStorage.setItem(storeKey,JSON.stringify({
      preferences:state.preferences, intervalMinutes:state.intervalMinutes, locked:state.locked, alwaysOnTop:state.alwaysOnTop
    })) } catch {}
  }
  function snapshot() {
    state.resolvedTheme = state.preferences.theme === 'system' ? (dark.matches ? 'dark' : 'light') : state.preferences.theme
    return structuredClone(state)
  }
  function emit() {
    note.hidden = !state.historyNotice
    note.textContent = state.historyNotice ?? ''
    for (const listener of listeners) listener(snapshot())
  }
  function chart() {
    const p = state.preferences
    state.charts = p.balanceChart === 'off' && p.rateChart === 'off' ? [] :
      (state.providers.codex?.data?.windows ?? []).map(w => buildSeries(samples,w,p.predictRate && p.showRecommended && p.rateChart !== 'off')).filter(Boolean)
  }
  function doWindow(fn, respectLock=true) {
    if ((!respectLock || !state.locked) && appWindow) void fn(appWindow).catch(()=>{})
  }
  function schedule() {
    clearTimeout(timer)
    state.nextRefreshAt = null
    if (!state.demo && !state.refreshing) {
      const ms = state.intervalMinutes * 60_000
      state.nextRefreshAt = Date.now()+ms
      timer = setTimeout(refresh,ms)
    }
  }
  async function refresh() {
    if (state.refreshing) return
    clearTimeout(timer)
    state.refreshing = true
    state.nextRefreshAt = null
    emit()
    try {
      if (state.demo) {
        state.providers = window.QdDemo.demoQuota()
        samples = []
      } else {
        const r = await invoke('refresh',{intervalMinutes:state.intervalMinutes})
        state.providers = r.providers
        const data = r.providers.codex?.data
        if (Array.isArray(data?.creditExpiries)) data.creditExpiries = data.creditExpiries.map(d => {
          const n=typeof d === 'string' ? Date.parse(d) : d
          return Number.isFinite(n) && n>0 && n<=8.64e15 ? n : null
        })
        samples = data ? r.history.flatMap(samplesFrom) : []
        state.historyNotice = r.historyNotice
      }
      state.fetchedAt = Object.values(state.providers).some(p=>p.data) ? Date.now() : null
    } catch {
      // Don't retain a previous account after an unsuccessful refresh.
      state.providers = { codex:{data:null,error:'刷新失败，请检查本机登录'}, glm:{data:null,error:'刷新失败'} }
      state.fetchedAt = null
      state.historyNotice = null
      samples = []
    } finally {
      state.refreshing=false
      chart()
      schedule()
      emit()
    }
  }
  function patch(update) {
    state.preferences=applyPreferencesPatch(state.preferences,update)
    persisted()
    chart()
    emit()
  }
  function lock(enabled) { state.locked=enabled===true; persisted(); emit() }
  function showSettings() {
    if (panel.open) return
    panel.replaceChildren()
    const caption = document.createElement('strong')
    caption.textContent='Rust 预览设置'
    panel.append(caption)
    const row = (title, control) => {
      const label=document.createElement('label')
      label.append(title,control)
      panel.append(label)
    }
    const select = (title, values, current, fn) => {
      const s=document.createElement('select')
      for (const [value,label] of Object.entries(values)) { const o=document.createElement('option'); o.value=value; o.textContent=label; s.append(o) }
      s.value=current
      s.addEventListener('change',()=>fn(s.value))
      row(title,s)
    }
    const check = (title, current, fn) => {
      const c=document.createElement('input')
      c.type='checkbox'; c.checked=current
      c.addEventListener('change',()=>{fn(c.checked)})
      row(title,c)
    }
    const p=state.preferences
    select('主题',window.QdPrefs.THEMES,p.theme,v=>patch({theme:v}))
    select('字号',{small:'小',medium:'中',large:'大'},p.fontSize,v=>patch({fontSize:v}))
    select('不透明度',{faint:'较透明',light:'淡',medium:'中',high:'浓',solid:'不透明'},p.cardOpacity,v=>patch({cardOpacity:v}))
    select('刷新频率',{1:'1 分钟',2:'2 分钟',5:'5 分钟',10:'10 分钟',15:'15 分钟',30:'30 分钟',60:'60 分钟'},state.intervalMinutes,v=>{
      state.intervalMinutes=Number(v); persisted(); schedule(); emit()
    })
    for (const [id,name] of [['codex','Codex'],['glm','GLM']]) check('显示 '+name,p.visible.includes(id),enabled=>{
      patch({visible:enabled?[...new Set([...state.preferences.visible,id])]:state.preferences.visible.filter(x=>x!==id)})
      panel.close(); showSettings()
    })
    for (const [key,label] of [['balanceChart','余额图'],['rateChart','消耗速率图']])
      select(label,window.QdPrefs.CHART_HEIGHTS,p[key],v=>patch({[key]:v}))
    for (const [key,label] of [['showMcp','显示 MCP'],['codexDaily','显示日建议'],['showForecast','显示预测'],
      ['showRecommended','显示参考消耗'],['predictRate','推算参考消耗'],['rateLogScale','对数刻度']])
      check(label,p[key],v=>patch({[key]:v}))
    check('窗口置顶',state.alwaysOnTop,v=>{state.alwaysOnTop=v; persisted(); doWindow(w=>w.setAlwaysOnTop(v),false); emit()})
    const help=document.createElement('small')
    help.textContent='GLM 仅从 GLM_API_KEY 环境变量读取。此预览不会导入 Electron 的旧配置、密钥或历史。'
    panel.append(help,button('完成','关闭设置',()=>panel.close()))
    panel.showModal()
  }
  window.quotaDeck = {
    state: async()=>snapshot(),
    subscribe: listener=>{listeners.add(listener);return()=>listeners.delete(listener)},
    lock, refresh, preferences:patch, menu:showSettings,
    openExtraWebsite() {},
    moveStart(){pendingMove=true},
    resizeStart(edge){if (Object.hasOwn(directions,edge)) doWindow(w=>w.startResizeDragging(directions[edge]))},
    gestureStep(){if(pendingMove){pendingMove=false;doWindow(w=>w.startDragging())}},
    gestureEnd(){pendingMove=false},
  }
  doWindow(w=>w.setAlwaysOnTop(state.alwaysOnTop),false)
  // Native tray refresh uses the same path as the button; demo is still offline.
  void appWindow?.listen?.('quota-tray-refresh', refresh)?.catch(()=>{})
  dark.addEventListener('change',emit)
  note.hidden=true
  // Verify the original renderer has painted the two synthetic cards, never live data.
  window.addEventListener('DOMContentLoaded', () => requestAnimationFrame(() => {
    if (document.getElementById('cards').children.length === 2 && state.demo)
      void invoke?.('renderer_ready').catch(()=>{})
  }))
})()
