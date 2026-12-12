'use strict'

;(() => {
  const invoke = window.__TAURI__?.core?.invoke
  const appWindow = window.__TAURI__?.window?.getCurrentWindow()
  const directions = { n:'North', s:'South', w:'West', e:'East', ne:'NorthEast', nw:'NorthWest', se:'SouthEast', sw:'SouthWest' }
  const listeners = new Set()
  const { normalizePreferences, applyPreferencesPatch } = window.QdPrefs

  const dark = matchMedia('(prefers-color-scheme: dark)')
  const storeKey = 'quota-deck-rust-display-v1'
  let saved = {}
  try { saved = JSON.parse(localStorage.getItem(storeKey)) || {} } catch {}
  const pages = ['通用','图表','供应商','关于']
  let page = pages.includes(saved.settingsPage) ? saved.settingsPage : pages[0]
  const defaults = {enabled:false, historyDays:14, sigmaMinutes:90, halfLifeDays:3}
  const weighted = {...defaults, enabled:saved.weighted?.enabled===true}
  for (const [key,choices] of Object.entries({historyDays:[7,14,28], sigmaMinutes:[30,90,180], halfLifeDays:[1,3,7]})) {
    if (choices.includes(saved.weighted?.[key])) weighted[key] = saved.weighted[key]
  }
  let smoothMinutes = [0,10,20,60].includes(saved.smoothMinutes) ? saved.smoothMinutes : 20
  const state = {
    disconnected:true, demo:false, refreshing:false, locked: saved.locked === true, alwaysOnTop: saved.alwaysOnTop !== false,
    intervalMinutes: Number.isInteger(saved.intervalMinutes) ? Math.max(1, Math.min(60, saved.intervalMinutes)) : 5,
    preferences: normalizePreferences(saved.preferences), providers:{},
    fetchedAt: null, nextRefreshAt: null, charts: [], extraCharts: {}, extraProviders: [], historyNotice:null,
  }
  const modes = { off:'关闭', simple:'简单', daily:'均分', complex:'复杂' }
  let mode = Object.hasOwn(modes,saved.rateForecastMode) ? saved.rateForecastMode :
    (state.preferences.predictRate ? 'simple' : 'daily')
  let timer, pendingMove = false, chartVersion = 0, hasSnapshot = false
  const extraResults = new Map(), extraPlots = new Map()
  const extraDisplay = new Map(Object.entries(saved.extraDisplay && typeof saved.extraDisplay === 'object' ? saved.extraDisplay : {}))
  let extraMutation = false
  const displayFor = source => {
    const values = extraDisplay.get(source.id)
    return Object.fromEntries(['daily','balance','rate'].map(k=>[k,
      typeof values?.[k] === 'boolean' ? values[k] : source.display?.[k] === true]))
  }
  function clearExtra(id) {
    extraResults.delete(id)
    extraPlots.delete(id)
    delete state.providers[id]
  }
  async function refreshExtras() {
    const epoch=liveEpoch
    let sources
    try { sources=await invoke('list_electron_sources') } catch { sources=[] }
    if (!Array.isArray(sources)) sources=[]
    if (state.disconnected || epoch!==liveEpoch) return
    const enabled=sources.filter(s=>s.saved)
    for (const old of state.extraProviders) {
      const next=enabled.find(s=>s.id===old.id)
      if (!next || next.revision!==old.revision) clearExtra(old.id)
    }
    state.extraProviders=enabled.map(s=>({id:s.id,name:s.name,revision:s.revision,hasWebsite:s.hasWebsite===true,display:displayFor(s)}))
    state.preferences=normalizePreferences(state.preferences,state.extraProviders.map(s=>s.id))
    for (let i=0;i<enabled.length;i+=4) {
      await Promise.all(enabled.slice(i,i+4).map(async source=>{
        try {
          const display = displayFor(source)
          const result = await invoke('refresh_extra_source', {
            id:source.id, revision:source.revision, intervalMinutes:state.intervalMinutes,
            smoothMinutes, showBalance:display.balance, showRate:display.rate
          })
          if (state.disconnected || epoch!==liveEpoch || result.source?.revision!==source.revision) return
          extraResults.set(source.id,result.provider)
          state.providers[source.id]=result.provider
          extraPlots.set(source.id,result.charts ?? [])
        } catch (error) {
          if (state.disconnected || epoch!==liveEpoch) return
          clearExtra(source.id)
          state.providers[source.id]={data:null,error:typeof error==='string' ? error : '供应商查询失败'}
        }
      }))
      if (state.disconnected || epoch!==liveEpoch) return
      chart()
      emit()
    }
  }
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
  const live = button('连接', '连接 Codex、GLM 与已授权供应商', async () => {
    if (state.refreshing || extraMutation || !invoke) return
    if (state.demo) return
    state.disconnected = !state.disconnected
    liveEpoch += 1
    extraResults.clear()
    extraPlots.clear()
    state.extraProviders = []
    state.preferences = normalizePreferences(state.preferences)
    live.textContent = state.disconnected ? '连接' : '断开'
    hasSnapshot = false
    ++chartVersion
    state.charts = []
    state.extraCharts = {}
    state.providers = {}
    state.historyNotice = null
    state.fetchedAt = null
    if (state.disconnected) {
      state.refreshing = true
      try { await invoke('clear_charts',{id:null}) }
      catch { state.historyNotice='无法清空本次图表缓存' }
      finally { state.refreshing = false }
    }
    await refresh()
  })
  live.disabled = !invoke
  footer.prepend(live)
  const panel = document.createElement('dialog')
  panel.setAttribute('aria-label','配额面板设置')
  document.body.append(panel)
  panel.addEventListener('close',()=>panel.querySelectorAll('input[type=password]').forEach(input=>{input.value=''}))
  footer.append(button('⚙','显示设置',()=>showSettings()),button('×','关闭面板',()=>doWindow(w=>w.close(),false)))
  const note=document.createElement('div')
  note.className='rust-history-note'
  note.setAttribute('role','status')
  document.getElementById('surface').append(note)
  function persisted() {
    try { localStorage.setItem(storeKey,JSON.stringify({
      settingsPage:page, weighted, smoothMinutes,
      rateForecastMode:mode, preferences:state.preferences, intervalMinutes:state.intervalMinutes, locked:state.locked, alwaysOnTop:state.alwaysOnTop,
      extraDisplay:Object.fromEntries(extraDisplay)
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
    state.extraCharts = Object.fromEntries(state.extraProviders.map(s => [
      s.id, s.display.balance || s.display.rate ? extraPlots.get(s.id) ?? [] : []
    ]))
  }

  // Only compute from the current native snapshot. Ignore late results after
  // a preference change, a refresh, or a disconnect.
  async function replot() {
    const version = ++chartVersion
    const p = state.preferences
    const previous = p.showLastWeek
    if (!hasSnapshot || state.disconnected || (!previous && p.balanceChart==='off' && p.rateChart==='off')) {
      state.charts = []
      return
    }
    try {
      const plots = await invoke('codex_charts', {
        mode:p.showRecommended && p.rateChart!=='off' ? mode : 'off',
        previous, weighted:{...weighted}, smoothMinutes, intervalMinutes:state.intervalMinutes
      })
      if (version === chartVersion && !state.disconnected) state.charts = plots
    } catch {
      if (version === chartVersion) {
        state.charts = []
        state.historyNotice = '图表计算失败'
      }
    }
  }

  async function replotSuppliers() {
    if (state.disconnected || !extraPlots.size) return
    const version = chartVersion, epoch = liveEpoch
    const datasets = await invoke('supplier_charts', {smoothMinutes,intervalMinutes:state.intervalMinutes}).catch(()=>null)
    if (!datasets || version !== chartVersion || epoch !== liveEpoch || state.disconnected) return
    for (const [id, rows] of Object.entries(datasets)) {
      if (extraPlots.has(id)) extraPlots.set(id,rows)
    }
    chart()
  }
  function updatePlots() {
    state.charts = []
    void Promise.all([replot(), replotSuppliers()]).then(emit)
  }
  function doWindow(fn, respectLock=true) {
    if ((!respectLock || !state.locked) && appWindow) void fn(appWindow).catch(()=>{})
  }
  function schedule() {
    clearTimeout(timer)
    state.nextRefreshAt = null
    if (!state.disconnected && !state.refreshing) {
      const ms = state.intervalMinutes * 60_000
      state.nextRefreshAt = Date.now()+ms
      timer = setTimeout(refresh,ms)
    }
  }
  async function refresh() {
    if (state.refreshing || extraMutation) return
    clearTimeout(timer)
    ++chartVersion
    hasSnapshot = false
    state.refreshing = true
    state.nextRefreshAt = null
    emit()
    try {
      if (state.disconnected) {
        state.providers = state.demo ? window.QdDemo.demoQuota() : {}
        state.charts = []
      } else {
        const r = await invoke('refresh',{intervalMinutes:state.intervalMinutes})
        state.providers = { ...r.providers, ...Object.fromEntries(extraResults) }
        const data = r.providers.codex?.data
        if (Array.isArray(data?.creditExpiries)) data.creditExpiries = data.creditExpiries.map(d => {
          const n=typeof d === 'string' ? Date.parse(d) : d
          return Number.isFinite(n) && n>0 && n<=8.64e15 ? n : null
        })
        hasSnapshot = true
        state.historyNotice = r.historyNotice
        await replot()
        chart()
        emit()
        await refreshExtras()
      }
      state.fetchedAt = Object.values(state.providers).some(p=>p.data) ? Date.now() : null
    } catch {
      // Don't retain a previous account after an unsuccessful refresh.
      state.providers = { ...Object.fromEntries(extraResults), codex:{data:null,error:'刷新失败，请检查本机登录'}, glm:{data:null,error:'刷新失败'} }
      state.fetchedAt = null
      state.historyNotice = null
      hasSnapshot = false
      state.charts = []
      ++chartVersion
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
    if (['showRecommended','showLastWeek','balanceChart','rateChart'].some(k=>Object.hasOwn(update,k))) updatePlots()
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
    updatePlots()
    schedule()
    emit()
  }
  function customSection(panel) {
    const message=document.createElement('small')
    message.setAttribute('role','status')
    const list=document.createElement('div')
    const load=async()=>{
      const g=++extraGeneration
      list.replaceChildren()
      message.textContent=''
      try {
        const sources=await invoke('list_electron_sources')
        if (g!==extraGeneration) return
        if (!sources.length) message.textContent='原版配置没有启用的供应商'
        for (const source of sources) {
          const row=document.createElement('div'), label=document.createElement('small')
          label.textContent=source.name+' · '+source.url+(source.saved ? ' · 已授权' : source.needsReview ? ' · 待重新授权' : '')
          const notice=document.createElement('small')
          const key=document.createElement('input')
          key.type='password'; key.maxLength=2048; key.autocomplete='off'
          key.setAttribute('aria-label',source.name+' API Key，不回填')
          key.placeholder='输入一次 Key'; key.disabled=true
          let reviewed=null
          const mutate=async(fn)=>{
            if (state.refreshing || extraMutation) { notice.textContent='请等本次刷新完成'; return }
            extraMutation=true
            try { await fn(); clearExtra(source.id); await load() }
            catch (e) { notice.textContent=typeof e==='string' ? e : '无法保存设置' }
            finally { extraMutation=false; if (!state.disconnected && !state.refreshing) await refresh() }
          }
          const authorize=button('保存并授权','允许此供应商按当前刷新间隔查询',async()=>{
            if (!reviewed) return
            await mutate(async()=>{
              const entered=key.value; key.value=''
              await invoke('authorize_extra_source',{id:source.id,revision:reviewed.source.revision,binding:reviewed.binding,key:entered})
            })
          })
          authorize.disabled=true
          const inspect=button('核对地址','查询 DNS，尚不访问额度接口',async()=>{
            key.value=''; key.disabled=true; authorize.disabled=true; reviewed=null
            try {
              const result=await invoke('inspect_extra_source',{id:source.id})
              if (g!==extraGeneration || result.source?.revision!==source.revision) {notice.textContent='配置已变更，请重读';return}
              reviewed=result
              notice.textContent=`${result.source.url} · ${result.header} · ${result.addresses.join(', ')}${result.private ? '（含私有地址，确认网络可信）' : ''}`
              key.disabled=false; authorize.disabled=false
            } catch (e) { notice.textContent=typeof e==='string' ? e : '无法核对地址' }
          })
          const revoke=button('忘记 Key','从 Windows 凭据库清除该 Key 并停止自动查询',()=>mutate(()=>invoke('clear_extra_source',{id:source.id})))
          row.append(label,inspect,key,authorize,revoke,notice)
          const views=document.createElement('span')
          for (const [field,text] of [['daily','按天'],['balance','余额图'],['rate','消耗图']]) {
            const choice=document.createElement('input'); choice.type='checkbox'; choice.checked=displayFor(source)[field]
            const title=document.createElement('label'); title.append(choice,text); views.append(title)
            choice.addEventListener('change',()=>{
              extraDisplay.set(source.id,{...extraDisplay.get(source.id),[field]:choice.checked})
              const card=state.extraProviders.find(s=>s.id===source.id)
              if (card) card.display=displayFor(source)
              if (!displayFor(source).balance && !displayFor(source).rate) {
                extraPlots.delete(source.id)
                void invoke('clear_charts',{id:source.id}).catch(()=>{})
              }
              persisted(); chart(); emit()
            })
          }
          row.append(views); list.append(row)
        }
      } catch(e) {
        if (g===extraGeneration) message.textContent=typeof e==='string' ? e : '无法读取供应商配置'
      }
    }
    panel.append(button('自定义供应商','读取配置及授权状态，不联网',load),list,message)
  }
  function showSettings() {
    if (panel.open) return
    panel.replaceChildren()
    const caption = document.createElement('strong')
    caption.textContent='Rust 预览设置'
    const nav = document.createElement('nav')
    const sections = new Map()
    function activate(title) {
      page = title
      for (const [name, {tab, section}] of sections) {
        section.hidden = name !== page
        tab.setAttribute('aria-pressed',String(!section.hidden))
      }
      panel.scrollTop = 0
    }
    panel.append(caption,nav)
    for (const title of pages) {
      const tab = button(title,title,()=>{activate(title);persisted()})
      const section = document.createElement('section')
      nav.append(tab)
      panel.append(section)
      sections.set(title,{tab,section})
    }
    activate(page)
    const [general, charts, providers, about] = [...sections.values()].map(p=>p.section)
    about.textContent='Quota Deck · Tauri / WebView2 · MIT · Shift + F10 打开设置'
    let group = general
    const row = (title, control) => {
      const label=document.createElement('label')
      label.append(title,control)
      group.append(label)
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
      state.intervalMinutes=Number(v); persisted(); updatePlots(); schedule(); emit()
    })
    for (const [id,name] of [['codex','Codex'],['glm','GLM']]) check('显示 '+name,p.visible.includes(id),enabled=>{
      patch({visible:enabled?[...new Set([...state.preferences.visible,id])]:state.preferences.visible.filter(x=>x!==id)})
      panel.close(); showSettings()
    })
    check('窗口置顶',state.alwaysOnTop,v=>{state.alwaysOnTop=v; persisted(); doWindow(w=>w.setAlwaysOnTop(v),false); emit()})
    group = charts
    for (const [key,label] of [['balanceChart','余额图'],['rateChart','消耗速率图']])
      select(label,window.QdPrefs.CHART_HEIGHTS,p[key],v=>patch({[key]:v}))
    for (const [key,label] of [['showMcp','显示 MCP'],['codexDaily','显示日建议'],['showForecast','显示预测'],
      ['showRecommended','显示参考消耗'],['showLastWeek','显示上周用量'],['rateLogScale','对数刻度']])
      check(label,p[key],v=>patch({[key]:v}))
    select('每日消耗量',window.QdPrefs.DAILY_USAGE_MODES,p.dailyUsageMode,v=>patch({dailyUsageMode:v}))
    select('蓝线平滑',{0:'关闭',10:'10 分钟',20:'20 分钟',60:'60 分钟'},smoothMinutes,v=>{
      smoothMinutes=Number(v); persisted(); updatePlots()
    })
    select('Codex 消耗预测',modes,mode,v=>{
      mode=v
      persisted()
      updatePlots()
      updateOptions()
    })
    const algorithm = document.createElement('div')
    const params = document.createElement('div')
    charts.append(algorithm,params)
    function updateOptions() {
      algorithm.hidden = mode !== 'complex'
      params.hidden = algorithm.hidden || !weighted.enabled
    }
    group = algorithm
    select('复杂预测算法',{calendar:'日历周期',weighted:'近期加权'},weighted.enabled?'weighted':'calendar',v=>{
      weighted.enabled = v==='weighted'
      persisted(); updateOptions(); updatePlots()
    })
    group = params
    for (const [key,label,values] of [
      ['historyDays','历史回看',{7:'7 天',14:'14 天',28:'28 天'}],
      ['sigmaMinutes','时段平滑半径',{30:'30 分钟',90:'90 分钟',180:'180 分钟'}],
      ['halfLifeDays','权重半衰期',{1:'1 天',3:'3 天',7:'7 天'}]
    ]) select(label,values,weighted[key],v=>{weighted[key]=Number(v); persisted(); updatePlots()})
    updateOptions()
    charts.append(button('重置计算参数','恢复平滑与加权参数',()=>{
      Object.assign(weighted,defaults)
      smoothMinutes=20
      persisted(); updatePlots(); panel.close(); showSettings()
    }))
    group = providers
    for (const [id,name] of [['codex','Codex'],['glm','GLM'],...state.extraProviders.map(s=>[s.id,s.name])]) {
      const p = state.providers[id]
      const stamp = p?.dataAt ? window.QuotaFormat.formatDateTime(p.dataAt) : ''
      const result = document.createElement('small')
      result.textContent = name+' · '+(p?.error || (stamp ? '已更新' : '等待查询'))+' '+stamp
      providers.append(result)
    }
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
          if (!state.disconnected) await refresh()
        } catch { status.textContent = save ? '未保存：请检查 Key 或 Windows 凭据权限' : '未清除：请检查 Windows 凭据权限' }
        finally { keyBusy = false }
      }
      const saveKey = button('保存 GLM Key','保存到 Windows 凭据管理器',()=>changeKey(true))
      const clearKey = button('清除本机 GLM Key','清除 Rust 版保存的 GLM Key',()=>changeKey(false))
      key.disabled = saveKey.disabled = clearKey.disabled = true
      providers.append(key,saveKey,clearKey,status)
      void refreshKeyStatus().catch(()=>{status.textContent='无法读取 Windows 凭据状态'})
      const imported = document.createElement('small')
      imported.setAttribute('role','status')
      general.append(button('沿用原版显示设置','只读原版显示设置，不读取任何账号或密钥',async()=>{
        try {
          inheritDisplay(await invoke('read_electron_display'))
          panel.close()
          showSettings()
        } catch { imported.textContent='未找到可读的原版显示设置；Rust 设置未改动' }
      }),imported)
      customSection(providers)
    }
    panel.append(button('完成','关闭设置',()=>panel.close()))
    panel.showModal()
  }
  window.quotaDeck = {
    state: async()=>snapshot(),
    subscribe: listener=>{listeners.add(listener);return()=>listeners.delete(listener)},
    lock, refresh, preferences:patch, menu:showSettings,
    openExtraWebsite(id) {
      const s=state.extraProviders.find(x=>x.id===id && x.hasWebsite)
      if(s) void invoke('open_extra_website',{id:s.id,revision:s.revision}).catch(()=>{})
    },
    moveStart(){pendingMove=true},
    resizeStart(edge){if (Object.hasOwn(directions,edge)) doWindow(w=>w.startResizeDragging(directions[edge]))},
    gestureStep(){if(pendingMove){pendingMove=false;doWindow(w=>w.startDragging())}},
    gestureEnd(){pendingMove=false},
  }
  doWindow(w=>w.setAlwaysOnTop(state.alwaysOnTop),false)
  // Native tray refresh uses the same path as the button; disconnected sessions stay offline.
  void appWindow?.listen?.('quota-tray-refresh', refresh)?.catch(()=>{})
  // This clock never requests fresh quotas.
  window.setInterval?.(() => {
    const p = state.preferences
    if (state.disconnected || !hasSnapshot || state.refreshing) return
    const jobs = []
    if (!p.showLastWeek && (p.balanceChart!=='off' || (p.rateChart!=='off' && p.showRecommended && mode!=='off'))) jobs.push(replot())
    if (extraPlots.size && p.rateChart!=='off' && p.showRecommended) jobs.push(replotSuppliers())
    if (jobs.length) void Promise.all(jobs).then(emit)
  },60000)
  dark.addEventListener('change',emit)
  note.hidden=true
  // Fixture data is available only on an explicit native smoke launch.
  window.addEventListener('DOMContentLoaded', async () => {
    if (!invoke || !await invoke('smoke_test').catch(()=>false) || liveEpoch) return
    state.demo = true
    live.disabled = true
    await refresh()
    requestAnimationFrame(() => {
      if (document.getElementById('cards').children.length === 2)
        void invoke('renderer_ready').catch(()=>{})
    })
  })
})()
