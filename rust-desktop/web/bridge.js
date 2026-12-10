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
  const extraResults = new Map()
  let liveEpoch = 0, extraGeneration = 0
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
    liveEpoch += 1
    extraResults.clear()
    state.extraProviders = []
    state.preferences = normalizePreferences(state.preferences)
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
        state.providers = { ...r.providers, ...Object.fromEntries(extraResults) }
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
      state.providers = { ...Object.fromEntries(extraResults), codex:{data:null,error:'刷新失败，请检查本机登录'}, glm:{data:null,error:'刷新失败'} }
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
    state.preferences=applyPreferencesPatch(state.preferences,update,state.extraProviders.map(s=>s.id))
    persisted()
    chart()
    emit()
  }
  function lock(enabled) { state.locked=enabled===true; persisted(); emit() }
  function inheritDisplay(saved) {
    const received = saved?.preferences
    if (!received || typeof received !== 'object') return
    const order = received.order
    const merged = { ...state.preferences, ...received, collapsed:{ ...state.preferences.collapsed, ...received.collapsed } }
    if (Array.isArray(order)) merged.order = [...new Set([...order, ...state.preferences.order])]
    state.preferences = normalizePreferences(merged)
    if (typeof saved.locked === 'boolean') state.locked = saved.locked
    if (typeof saved.alwaysOnTop === 'boolean') {
      state.alwaysOnTop = saved.alwaysOnTop
      doWindow(w=>w.setAlwaysOnTop(state.alwaysOnTop),false)
    }
    if ([1,2,5,10,15,30,60].includes(saved.intervalMinutes)) state.intervalMinutes = saved.intervalMinutes
    persisted()
    chart()
    schedule()
    emit()
  }
  function customSection(panel) {
    const message = document.createElement('small')
    message.setAttribute('role','status')
    const list = document.createElement('div')
    panel.append(button('读取原版自定义供应商','只读原版供应商配置，不自动联网',async()=>{
      const g=++extraGeneration
      list.replaceChildren()
      message.textContent=''
      extraResults.clear()
      for (const old of state.extraProviders) delete state.providers[old.id]
      state.extraProviders=[]
      state.preferences=normalizePreferences(state.preferences)
      emit()
      try {
        const sources=await invoke('list_electron_sources')
        if (g!==extraGeneration) return
        if (!sources.length) message.textContent='原版配置没有启用的供应商'
        for (const source of sources) {
          const row = document.createElement('div')
          const label=document.createElement('small')
          label.textContent=source.name+' · '+source.url
          const credential=document.createElement('input')
          credential.type='password'
          credential.maxLength=2048
          credential.autocomplete='off'
          credential.setAttribute('aria-label',source.name+' API Key，仅本次查询')
          credential.placeholder='Key 不保存，仅本次查询'
          const test=button('查询一次','核对上方 HTTPS 地址后查询一次',async()=>{
            if (state.demo) { message.textContent='请先点面板的「连接」'; return }
            const epoch=liveEpoch
            const key=credential.value
            credential.value=''
            test.disabled=true
            try {
              const r=await invoke('query_electron_source',{ id:source.id,revision:source.revision,key })
              if (g!==extraGeneration || epoch!==liveEpoch || state.demo) return
              if (!state.extraProviders.some(x=>x.id===source.id)) state.extraProviders.push({id:source.id,name:source.name})
              extraResults.set(source.id,r.provider)
              state.providers[source.id]=r.provider
              state.preferences=normalizePreferences(state.preferences,state.extraProviders.map(x=>x.id))
              message.textContent='查询成功，额度卡已显示'
              emit()
            } catch (e) {
              if (g===extraGeneration && epoch===liveEpoch) message.textContent=typeof e==='string' ? e : '查询失败'
            } finally { test.disabled=false }
          })
          row.append(label,credential,test)
          list.append(row)
        }
      } catch (e) {
        if (g===extraGeneration) message.textContent=typeof e==='string' ? e : '无法读取原版供应商配置'
      }
    }),list,message)
  }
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
    if (invoke) {
      const status = document.createElement('small')
      status.setAttribute('role','status')
      const key = document.createElement('input')
      key.type = 'password'
      key.autocomplete = 'off'
      key.maxLength = 2048
      key.setAttribute('aria-label','GLM API Key')
      key.placeholder = '不会回填已保存的密钥'
      let keyBusy = false
      const refreshKeyStatus = async () => {
        const s = await invoke('glm_key_status')
        status.textContent = s.environment ? 'GLM_API_KEY 环境变量优先' :
          s.error ? '无法读取 Windows 凭据' : s.saved ? 'GLM Key 已在 Windows 凭据中保存' :
          s.supported ? '尚未保存 GLM Key' : '此系统仅支持 GLM_API_KEY 环境变量'
        key.disabled = !s.supported
        saveKey.disabled = clearKey.disabled = !s.supported
      }
      const changeKey = async (save) => {
        if (keyBusy) return
        if (state.refreshing) { status.textContent='请等本次刷新完成后再改 Key'; return }
        keyBusy = true
        try {
          if (save) {
            const value=key.value
            key.value=''
            await invoke('save_glm_key', {key:value})
          } else {
            key.value=''
            await invoke('clear_glm_key')
          }
          await refreshKeyStatus()
          if (!state.demo) await refresh()
        } catch { status.textContent = save ? '未保存：请检查 Key 或 Windows 凭据权限' : '未清除：请检查 Windows 凭据权限' }
        finally { keyBusy = false }
      }
      const saveKey = button('保存 GLM Key','保存到 Windows 凭据管理器',()=>changeKey(true))
      const clearKey = button('清除本机 GLM Key','清除 Rust 版保存的 GLM Key',()=>changeKey(false))
      key.disabled = saveKey.disabled = clearKey.disabled = true
      panel.append(key,saveKey,clearKey,status)
      void refreshKeyStatus().catch(()=>{status.textContent='无法读取 Windows 凭据状态'})
      const imported = document.createElement('small')
      imported.setAttribute('role','status')
      panel.append(button('沿用原版显示设置','只读原版显示设置，不读取任何账号或密钥',async()=>{
        try {
          inheritDisplay(await invoke('read_electron_display'))
          panel.close()
          showSettings()
        } catch { imported.textContent='未找到可读的原版显示设置；Rust 设置未改动' }
      }),imported)
      customSection(panel)
    }
    panel.append(button('完成','关闭设置',()=>panel.close()))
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
