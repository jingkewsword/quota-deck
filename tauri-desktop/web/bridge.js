'use strict'

;(() => {
  const invoke = window.__TAURI__?.core?.invoke
  const appWindow = window.__TAURI__?.window?.getCurrentWindow()
  const directions = { n:'North', s:'South', w:'West', e:'East', ne:'NorthEast', nw:'NorthWest', se:'SouthEast', sw:'SouthWest' }
  const listeners = new Set()
  const { normalizePreferences, applyPreferencesPatch } = window.QdPrefs

  const dark = matchMedia('(prefers-color-scheme: dark)')
  const storeKey = 'quota-deck-rust-display-v1'
  let saved = {}, storageNotice=null
  try { saved = JSON.parse(localStorage.getItem(storeKey)) || {} }
  catch { storageNotice='显示设置读取失败，本次使用默认设置' }
  const storedPreferences = saved.preferences ?? {}
  const early = window.earlyReset.create(saved.earlyResets, () => {
    persisted()
    emit()
    void replot(true).then(emit)
  })
  const oldVisible = Array.isArray(storedPreferences.visible) ? storedPreferences.visible : ['codex']
  const useNewVisibilityDefaults = saved.visibilityDefaultsV2 !== true
  const wasOnlyBuiltInDefaults = oldVisible.length === 2 && oldVisible.includes('codex') && oldVisible.includes('glm')
  const initialVisible = useNewVisibilityDefaults && wasOnlyBuiltInDefaults ? ['codex'] : oldVisible
  const view=window.QdPrefs.normalizeSettingsView(saved.settingsView)
  const channel=window.BroadcastChannel ? new BroadcastChannel('quota-deck-settings-v2') : null
  let trayQueue=Promise.resolve()
  let pendingDialog=null, knownSources=[], traySignature='', version='Tauri'
  const adaptiveDefaults={showUsageAdvice:true,creditDeadline:true,deadlineMinutes:60}
  let adaptive={
    showUsageAdvice:saved.weighted?.showUsageAdvice!==false,
    creditDeadline:saved.weighted?.creditDeadline!==false,
    deadlineMinutes:Number.isInteger(saved.weighted?.deadlineMinutes)?Math.min(360,Math.max(5,saved.weighted.deadlineMinutes)):60
  }
  const validLength=n=>Number.isSafeInteger(n)&&n>=80
  const state = {
    edgeAutoHide:saved.edgeAutoHide!==false,edgeLength:validLength(saved.edgeLength)?saved.edgeLength:96,
    edgeReverse:saved.edgeReverse===true,edgePower:saved.edgePower===true,
    weeklyDepth:0, previewNextWeek:false,
    weeklyView:saved.weeklyView==='untilExpiry'?'untilExpiry':'week',
    balanceBackfill:saved.balanceBackfill!==false, floatingFooter:saved.floatingFooter!==false,
    observer:false, disconnected:true, demo:false, refreshing:false, locked: saved.locked === true, alwaysOnTop: saved.alwaysOnTop !== false,
    intervalMinutes: Number.isInteger(saved.intervalMinutes) ? Math.max(1, Math.min(60, saved.intervalMinutes)) : 5,
    preferences: normalizePreferences({...storedPreferences,visible:initialVisible}), providers:{},
    fetchedAt: null, nextRefreshAt: null, charts: [], extraCharts: {}, extraProviders: [], historyNotice:null,
  }
  state.storageNotice=storageNotice
  const configFailure='额外供应商配置读取失败，请检查配置文件'
  const modes={adaptive:'自适应预测',off:'关闭',daily:'均分预测',advanced:'高级预测'}
  const old=saved.rateForecastMode
  let mode=Object.hasOwn(modes,old)?old:old==='complex'&&!saved.weighted?.enabled?'adaptive':
    state.preferences.showRecommended?'advanced':'off'
  if(!saved.preferences?.tuning) {
    state.preferences.tuning=window.QdPrefs.normalizeTuning({...saved.weighted,smoothMinutes:saved.smoothMinutes})
  }
  const tuning=()=>({...state.preferences.tuning,...adaptive})
  state.preferences.showRecommended=mode!=='off'
  state.preferences.predictRate=mode!=='off'
  let weeklyOffset = 0 // Temporary arrow navigation always starts on this week.
  let timer, pendingMove = null, chartVersion = 0, hasSnapshot = false
  const extraResults = new Map(), extraPlots = new Map()
  const extraDisplay = new Map(Object.entries(saved.extraDisplay && typeof saved.extraDisplay === 'object' ? saved.extraDisplay : {}))
  let sourceGeneration=0, reloadAfterRefresh=false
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
  async function refreshExtras(manual) {
    const epoch=liveEpoch, generation=sourceGeneration
    let sources
    try { sources=await invoke('list_electron_sources') } catch { sources=null }
    if (state.disconnected || epoch!==liveEpoch || generation!==sourceGeneration) return
    state.configNotice=Array.isArray(sources)?null:configFailure
    if (!Array.isArray(sources)) sources=[]
    knownSources=sources
    const enabled=sources.filter(s=>s.saved)
    for (const old of state.extraProviders) {
      const next=enabled.find(s=>s.id===old.id)
      if (!next || next.revision!==old.revision) clearExtra(old.id)
    }
    state.extraProviders=sources.map(s=>({id:s.id,name:s.name,revision:s.revision,hasWebsite:s.hasWebsite===true,display:displayFor(s)}))
    state.preferences=normalizePreferences(state.preferences,knownSources.map(s=>s.id))
    for (let i=0;i<enabled.length;i+=4) {
      await Promise.all(enabled.slice(i,i+4).map(async source=>{
        try {
          const result = await invoke('refresh_extra_source', {
            id:source.id, revision:source.revision, intervalMinutes:state.intervalMinutes,
            ...(source.loopback ? {manual} : {}),
            smoothMinutes:state.preferences.tuning.smoothMinutes, weighted:tuning()
          })
          if (state.disconnected || epoch!==liveEpoch || generation!==sourceGeneration || result.source?.revision!==source.revision) return
          extraResults.set(source.id,result.provider)
          state.providers[source.id]=result.provider
          extraPlots.set(source.id,result.charts ?? [])
        } catch (error) {
          if (state.disconnected || epoch!==liveEpoch || generation!==sourceGeneration) return
          clearExtra(source.id)
          state.providers[source.id]={data:null,error:typeof error==='string' ? error : '供应商查询失败'}
        }
      }))
      if (state.disconnected || epoch!==liveEpoch || generation!==sourceGeneration) return
      chart()
      emit()
    }
  }
  let liveEpoch = 0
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
  async function toggleLive() {
    if (state.refreshing || !invoke) return
    if (state.demo) return
    state.disconnected = !state.disconnected
    state.observer = false
    state.takeoverAt = null
    liveEpoch += 1
    extraResults.clear()
    extraPlots.clear()
    state.extraProviders = []
    state.preferences = normalizePreferences(state.preferences,knownSources.map(x=>x.id))
    live.dataset.tooltip=state.disconnected?'连接 Codex、GLM 与已授权供应商':'断开连接并清除本次视图'
    live.setAttribute('aria-label',live.dataset.tooltip)
    live.textContent = state.disconnected ? '连接' : '断开'
    hasSnapshot = false
    state.weeklyDepth = 0
    state.previewNextWeek = false
    weeklyOffset = 0
    ++chartVersion
    state.charts = []
    state.extraCharts = {}
    state.providers = {}
    early.bind(null)
    state.historyNotice = null
    state.chartNotice = null
    state.fetchedAt = null
    if (state.disconnected) {
      state.refreshing = true
      try { await invoke('clear_charts',{id:null}) }
      catch { state.historyNotice='无法清空本次图表缓存' }
      finally { state.refreshing = false }
    }
    await refresh()
  }
  const live = button('连接', '连接 Codex、GLM 与已授权供应商', toggleLive)
  live.disabled = !invoke
  live.hidden = true
  footer.prepend(live)
  const note=document.createElement('div')
  note.className='rust-history-note'
  note.setAttribute('role','status')
  document.getElementById('surface').append(note)
  function persisted() {
    try { localStorage.setItem(storeKey,JSON.stringify({
      settingsView:view, weighted:adaptive,visibilityDefaultsV2:true,
      earlyResets:early.serialize(),
      edgeAutoHide:state.edgeAutoHide,edgeLength:state.edgeLength,
      edgeReverse:state.edgeReverse,edgePower:state.edgePower,
      weeklyView:state.weeklyView,balanceBackfill:state.balanceBackfill,floatingFooter:state.floatingFooter,
      rateForecastMode:mode, preferences:state.preferences, intervalMinutes:state.intervalMinutes, locked:state.locked, alwaysOnTop:state.alwaysOnTop,
      extraDisplay:Object.fromEntries(extraDisplay)
    })); state.storageNotice=null }
    catch { state.storageNotice='显示设置保存失败，重启后可能丢失更改' }
  }
  function snapshot() {
    state.resolvedTheme = state.preferences.theme === 'system' ? (dark.matches ? 'dark' : 'light') : state.preferences.theme
    state.appearance=window.QdPrefs.appearanceValues(state.preferences)
    const result=structuredClone(state)
    result.earlyResetAt = early.current()?.at ?? null
    // The upstream renderer also drives the built-in GLM details button through extraFooter.
    result.extraProviders.unshift({id:'glm',name:'GLM Coding Plan',hasWebsite:true})
    for(const source of knownSources) {
      if(!state.observer && !source.saved && !state.disconnected)result.providers[source.id]={needsAuthorization:true}
    }
    // Only authorized sources can supply readings or measured chart data.
    const active=new Set(['codex','glm',...state.extraProviders.map(x=>x.id)])
    result.preferences.order=result.preferences.order.filter(id=>active.has(id))
    result.preferences.visible=result.preferences.visible.filter(id=>active.has(id))
    if(!result.preferences.visible.length)result.preferences.visible=['codex']
    return result
  }
  function emit() {
    const notices=[state.historyNotice,state.chartNotice,state.configNotice,state.storageNotice].filter(Boolean)
    note.hidden = !notices.length
    note.textContent = notices.join(' · ')
    // A page rendering failure must not turn a successful refresh into a
    // false login error or discard the native snapshot.
    for (const listener of listeners) {
      try { listener(snapshot()) }
      catch { note.hidden=false;note.textContent='挂件绘制失败，请切换图表或重新加载' }
    }
    publish()
  }
  function chart() {
    state.extraCharts = Object.fromEntries(state.extraProviders.map(s => {
      const byDay = extraDisplay.get(s.id)?.naturalDay === true
      const plots = extraPlots.get(s.id) ?? []
      s.dailyWindowIds = s.display.daily && !byDay ? plots.filter(
        plot => plot.naturalDay && plot.end - plot.start === 7 * 86400000
      ).map(plot => plot.id) : []
      const visible = s.display.balance || s.display.rate
      return [s.id, visible ? plots.map(({naturalDay,...cycle}) => ({
        ...(byDay && naturalDay ? naturalDay : cycle), owner:s.id
      })) : []]
    }))
  }

  // Only compute from the current native snapshot. Ignore late results after
  // a preference change, a refresh, or a disconnect.
  async function replot(keepOnError=false) {
    const version = ++chartVersion
    const p = state.preferences
    if (state.disconnected || (!weeklyOffset && p.balanceChart==='off' && p.rateChart==='off')) {
      state.charts = []
      state.chartNotice = null
      return
    }
    if (!hasSnapshot) return
    try {
      const plots = await invoke('codex_charts', {
        mode:p.showRecommended && p.rateChart!=='off' ? mode : 'off',
        weeklyOffset, weighted:tuning(), smoothMinutes:p.tuning.smoothMinutes, intervalMinutes:state.intervalMinutes,
        earlyReset:early.advice()
      })
      if (version === chartVersion && !state.disconnected) {
        state.charts = plots
        state.chartNotice = null
      }
    } catch {
      if (version === chartVersion) {
        if (!keepOnError) state.charts = []
        // Rapid clicks may have advanced several pages. Resume from the week
        // that is actually still visible, not the last attempted destination.
        weeklyOffset = state.charts.find(s => Number.isInteger(s.weekOffset))?.weekOffset ?? 0
        if (weeklyOffset) state.previewNextWeek = false
        state.chartNotice = '图表计算失败'
      }
    }
  }

  async function replotSuppliers() {
    if (state.disconnected || !extraPlots.size) return
    const version = chartVersion, epoch = liveEpoch
    const requested = new Map(extraPlots)
    const datasets = await invoke('supplier_charts', {smoothMinutes:state.preferences.tuning.smoothMinutes,weighted:tuning(),intervalMinutes:state.intervalMinutes}).catch(()=>null)
    if (!datasets || version !== chartVersion || epoch !== liveEpoch || state.disconnected) return
    for (const [id, rows] of Object.entries(datasets)) {
      // A delayed drawing must not reinstate an old source revision or erase a newer reading.
      if (requested.has(id) && extraPlots.get(id) === requested.get(id)) extraPlots.set(id,rows)
    }
    chart()
  }
  let plotUpdate = 0
  function updatePlots(sizing=false) {
    const generation = ++plotUpdate
    state.chartSizingPending = sizing
    // Keep the last complete drawing until its replacement has arrived.
    void Promise.all([replot(true), replotSuppliers()]).then(() => {
      if (generation === plotUpdate) state.chartSizingPending = false
      emit()
    })
  }
  function doWindow(fn, respectLock=true) {
    if ((!respectLock || !state.locked) && appWindow) void fn(appWindow).catch(()=>{})
  }
  const poll = () => refresh(true)
  function schedule() {
    clearTimeout(timer)
    state.nextRefreshAt = null
    if (!state.disconnected && !state.refreshing) {
      const now = Date.now()
      const ms = state.takeoverAt ? Math.min(3600000, Math.max(0,state.takeoverAt-now))
        : state.observer ? 30_000 : state.intervalMinutes * 60_000
      state.nextRefreshAt = now+ms
      timer = setTimeout(poll,ms)
    }
  }
  async function refresh(automatic=false) {
    if (state.refreshing) return
    clearTimeout(timer)
    ++chartVersion
    hasSnapshot = false
    state.refreshing = true
    state.takeoverAt = null
    state.nextRefreshAt = null
    emit()
    try {
      if (state.disconnected) {
        state.providers = state.demo ? window.QdDemo.demoQuota() : {}
        early.bind(state.demo ? '0'.repeat(64) : null,state.providers.codex?.data)
        state.charts = []
      } else {
        const r = await invoke('refresh',{intervalMinutes:state.intervalMinutes,automatic:automatic===true})
        if (r.observer && Number.isSafeInteger(r.takeoverAt)) state.takeoverAt=r.takeoverAt
        const wasFollowing = state.observer
        state.observer = r.observer === true
        if (state.observer || wasFollowing) {
          extraResults.clear()
          extraPlots.clear()
          state.extraProviders = []
          if (state.observer) {
            for (const {provider,...source} of r.followed ?? []) {
              state.extraProviders.push({...source,display:displayFor(source)})
              extraResults.set(source.id,provider)
              extraPlots.set(source.id,[])
            }
            state.preferences=normalizePreferences(state.preferences,state.extraProviders.map(s=>s.id))
          }
        }
        state.providers = { ...r.providers, ...Object.fromEntries(extraResults) }
        const data = r.providers.codex?.data
        early.bind(r.displayKey,data)
        if (Array.isArray(data?.creditExpiries)) data.creditExpiries = data.creditExpiries.map(d => {
          const n=typeof d === 'string' ? Date.parse(d) : d
          return Number.isFinite(n) && n>0 && n<=8.64e15 ? n : null
        })
        state.weeklyDepth = Number.isInteger(r.weeklyDepth) ? Math.min(8, Math.max(0, r.weeklyDepth)) : 0
        weeklyOffset = Math.min(weeklyOffset, state.weeklyDepth)
        if (!data?.windows?.some(w => w.periodMs===7*86400000 && Number.isFinite(w.resetAt))) {
          state.previewNextWeek = false
        }
        hasSnapshot = true
        state.historyNotice = r.historyNotice
        await replot()
        chart()
        emit()
        if (state.observer) await replotSuppliers()
        else await refreshExtras(automatic!==true)
      }
      // Replotting or displaying stale data does not advance its acquisition time.
      state.fetchedAt = Math.max(0,...Object.values(state.providers).map(p=>p?.dataAt || 0)) || null
    } catch {
      if (state.observer) { extraResults.clear(); extraPlots.clear(); state.extraProviders=[] }
      // Don't retain a previous account after an unsuccessful refresh.
      early.bind(null)
      state.providers = { ...Object.fromEntries(extraResults), codex:{data:null,error:'刷新失败，请检查本机登录'}, glm:{data:null,error:'刷新失败'} }
      state.fetchedAt = null
      state.historyNotice = null
      state.chartNotice = null
      weeklyOffset = 0
      state.previewNextWeek = false
      state.weeklyDepth = 0
      hasSnapshot = false
      state.charts = []
      ++chartVersion
    } finally {
      state.refreshing=false
      chart()
      schedule()
      emit()
      if(reloadAfterRefresh&&!state.disconnected){
        reloadAfterRefresh=false
        await refresh()
      }
    }
  }
  function stepWeek(delta) {
    if (state.disconnected || (!hasSnapshot && !state.refreshing) || ![-1, 1].includes(delta)) return
    // Next week only needs the current reset and known coupon dates. Keep the
    // current plots intact and never send negative offsets to the native API.
    const current = state.previewNextWeek ? -1 : weeklyOffset
    const next = current + delta
    if (next < -1 || next > state.weeklyDepth) return
    if (next === -1 || state.previewNextWeek) {
      state.previewNextWeek = next === -1
      state.chartNotice = null
      emit()
      return
    }
    weeklyOffset = next
    if (!hasSnapshot) return // The in-flight refresh will render the selected week.
    // Paging only uses the in-memory Codex snapshot; do not refresh suppliers.
    void replot(true).then(emit)
  }
  function patch(update) {
    const previous=state.preferences
    state.preferences=applyPreferencesPatch(previous,update,knownSources.map(s=>s.id))
    persisted()
    // Low/medium/high are heights, not different data sets. Keep the existing
    // charts mounted rather than producing a short, empty intermediate frame.
    const toggledChart=['balanceChart','rateChart'].some(key=>(previous[key]==='off')!==(state.preferences[key]==='off'))
    const changedPlot = ['showRecommended','tuning'].some(k=>Object.hasOwn(update,k))
    if (toggledChart || changedPlot) updatePlots(toggledChart && !changedPlot)
    emit()
  }
  // Keep a short standard length intact when the power tube needs more room.
  const edgeMin = () => state.edgePower ? 112 : 80
  const edgeLength = () => Math.max(edgeMin(), state.edgeLength)
  const requestDock = action=>invoke('dock_widget',{action,enabled:state.edgeAutoHide,length:edgeLength()})
  const dock = action=>requestDock(action)
    .catch(()=>{state.storageNotice='贴边窗口操作失败';emit()})
  function lock(enabled) {
    state.locked=enabled===true
    if (state.locked) pendingMove=null
    persisted()
    emit()
  }
  function inheritDisplay(saved) {
    const received = saved?.preferences
    state.previewNextWeek = false
    weeklyOffset = 0
    if (!received || typeof received !== 'object') return
    const order = received.order
    const merged = { ...state.preferences, ...received, collapsed:{ ...state.preferences.collapsed, ...received.collapsed } }
    if (Array.isArray(order)) merged.order = [...new Set([...order, ...state.preferences.order])]
    state.preferences = normalizePreferences(merged,knownSources.map(x=>x.id))
    if(received.showRecommended===false)mode="off"
    else if(received.predictRate===true)mode="advanced"
    else if(mode==="off")mode="daily"
    if (validLength(saved.edgeLength)) state.edgeLength=saved.edgeLength
    if (typeof saved.edgeAutoHide==='boolean') {
      state.edgeAutoHide=saved.edgeAutoHide
      void dock('configure')
    }
    if (typeof saved.locked === 'boolean') state.locked = saved.locked
    if (state.locked) pendingMove=null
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
  // Only non-secret view preferences and display status cross to the settings WebView.
  const send=(type,value)=>channel?.postMessage({type,value})
  const shell=action=>invoke('widget_action',{action}).catch(()=>send('notice','操作未完成，请检查本机权限'))
  async function loadSources(){
    const epoch=liveEpoch, generation=sourceGeneration
    const sources=await invoke('list_electron_sources').catch(()=>null)
    if(generation!==sourceGeneration)return
    if(epoch!==liveEpoch)return
    state.configNotice=Array.isArray(sources)?null:configFailure
    if(!Array.isArray(sources))return
    knownSources=sources
    const ids=new Set(sources.map(s=>s.id))
    for(const id of extraDisplay.keys())if(!ids.has(id))extraDisplay.delete(id)
    state.extraProviders=state.extraProviders.filter(s=>ids.has(s.id))
    state.preferences=normalizePreferences(saved.preferences && !sourceGeneration && !hasSnapshot && !state.fetchedAt ?
      {...state.preferences,order:saved.preferences.order,visible:initialVisible,collapsed:saved.preferences.collapsed}:state.preferences,
      sources.map(x=>x.id))
  }
  function open(id){
    pendingDialog=id||null
    return invoke('open_settings').then(()=>{if(id)send('dialog',id)}).catch(()=>{
      state.historyNotice='设置窗口无法打开';emit()
    })
  }
  function setDisplay(source,key,value){
    const id=source.id
    if(key)extraDisplay.set(id,{...extraDisplay.get(id),[key]:value})
    else extraDisplay.delete(id)
    const next=displayFor(source)
    const card=state.extraProviders.find(x=>x.id===id)
    if(card)card.display=next
    // chart() masks hidden plots. Keep the last drawing for instant re-enable;
    // revocation, revision changes and disconnect still invalidate it.
    persisted();chart();emit()
  }
  function adjust(key,value){
    if(key==='edgeLength') {
      if(!validLength(value)||value<edgeMin()||value===edgeLength())return
      state.edgeLength=value
      persisted()
      if(state.edgeAutoHide)void dock('configure')
      publish()
      return
    }
    if(key==='showUsageAdvice' && typeof value==='boolean') adaptive.showUsageAdvice=value
    else if(key==='creditDeadline' && typeof value==='boolean') adaptive.creditDeadline=value
    else if(key==='deadlineMinutes' && Number.isInteger(value)&&value>=5&&value<=360) adaptive.deadlineMinutes=value
    else if(Object.hasOwn(window.QdPrefs.TUNING_RANGES,key))return patch({tuning:{[key]:value}})
    else if(Object.hasOwn(window.QdPrefs.APPEARANCE_RANGES,key))return patch({[key]:value})
    else return
    persisted();updatePlots();emit()
  }
  function weeklyView(value) {
    if(!['week','untilExpiry'].includes(value)||state.weeklyView===value)return
    state.weeklyView=value
    persisted()
    emit()
  }
  function displayOption(key,value) {
    if(!['balanceBackfill','floatingFooter','edgeAutoHide','edgeReverse','edgePower'].includes(key))return
    const before=edgeLength()
    state[key]=value===true
    if(key==='edgeAutoHide'||(state.edgeAutoHide && before!==edgeLength()))void dock('configure')
    persisted()
    emit()
  }
  async function weeklyReport(){
    if(!hasSnapshot||state.disconnected||state.refreshing)return
    try {
      await invoke('open_weekly_report',{week:weeklyOffset||1,smoothMinutes:state.preferences.tuning.smoothMinutes,light:state.resolvedTheme==='light',weighted:tuning()})
    } catch { state.historyNotice='无法打开用量历史';emit() }
  }
  function controls(){
    return window.quotaControls({state,patch,displayFor,setDisplay,modes,mode,open,shell,refresh,lock,view,version,
      edgeLength:edgeLength(),edgeMin:edgeMin(),
      weeklyView,weeklyReport,displayOption,hasSnapshot,early,connect:()=>live.click(),
      tuning:tuning(),adjust,sources:knownSources,overrides:extraDisplay,plots:extraPlots,
      setMode(next){mode=next;patch({predictRate:mode!=='off',showRecommended:mode!=='off'})},
      interval(n){state.intervalMinutes=n;persisted();schedule();emit()},
      top(v){state.alwaysOnTop=v;persisted();doWindow(w=>w.setAlwaysOnTop(v),false);emit()},
      async inherit(){
        try{inheritDisplay(await invoke('read_electron_display'))}
        catch{send('notice','未找到可读的原版设置')}
      },
      async test(source){
        try{
          await invoke('test_source',{id:source.id,revision:source.revision||''})
          send('notice',source.name+' · 连接成功')
        }catch{send('notice',source.name+' · 连接失败，请核对配置与授权')}
      }
    })
  }
  function nativeItems(model) {
    return model.items.filter(i=>!['inherit','balanceChart','rateChart'].includes(i.id)).map(item=>item.id==='window'?
      {...item,children:item.children.filter(c=>!c.settingsOnly)}:item)
  }
  function publish(){
    if(!channel)return
    state.resolvedTheme=state.preferences.theme==='system'?(dark.matches?'dark':'light'):state.preferences.theme
    const {model}=controls()
    send('model',model)
    const summary=[state.demo?'演示 · Quota Deck':'Quota Deck']
    for(const id of state.preferences.visible){
      const p=state.providers[id]
      const w=p?.data?.tokenWindow||p?.data?.weeklyWindow||p?.data?.windows?.[0]
      const name=id==='glm'?'GLM':id==='codex'?'Codex':knownSources.find(x=>x.id===id)?.name
      if(!name)continue
      let value=p?.error?'离线':state.disconnected?'未连接':'…'
      if(Number.isFinite(w?.usedPercent)){
        value=state.preferences.showRemaining?'余 '+Math.round(100-w.usedPercent)+'%':Math.round(w.usedPercent)+'%'
        const until=w.resetAt-Date.now()
        const earlyAt=id==='codex' && w.periodMs===7*86400000 && early.current()?.at
        if(earlyAt)value+='，'+window.earlyReset.text.countdown(earlyAt-Date.now())
        else if(until>0)value+='，'+window.QuotaFormat.formatCountdown(until)+'后重置'
        if(p.error)value+='（沿用旧数据）'
      }
      summary.push(name+' '+value)
    }
    const payload={items:nativeItems(model),summary:summary.join(' · ').slice(0,120)}
    const signature=JSON.stringify(payload)
    if(signature!==traySignature){
      traySignature=signature
      trayQueue=trayQueue.then(()=>{if(signature===traySignature)return invoke('sync_tray',payload)}).catch(()=>{traySignature=''})
    }
  }
  if(channel)channel.onmessage=async({data:{type,value}})=>{
    if(type==='read'){
      publish()
      if(pendingDialog)send('dialog',pendingDialog)
    }else if(type==='opened')pendingDialog=null
    else if(type==='select')controls().select(value)
    else if(type==='navigate'){
      Object.assign(view,window.QdPrefs.normalizeSettingsView(value));persisted()
    }else if(type==='reset'){
      adaptive={...adaptiveDefaults};patch({tuning:window.QdPrefs.normalizeTuning()})
    }else if(type==='adjust')adjust(value.key,value.amount)
    else if(type==='changed'||type==='networkChanged'){
      // Network settings don't change provider identity or invalidate cached charts.
      if(value==='codex'||type==='networkChanged'){
        if(!state.disconnected){
          if(state.refreshing)reloadAfterRefresh=true
          else await refresh()
        }
        return
      }
      ++sourceGeneration
      if(state.refreshing&&!state.disconnected)reloadAfterRefresh=true
      if(value){
        clearExtra(value)
        chart()
        emit()
      }
      await loadSources()
      persisted()
      if(!state.disconnected&&!state.refreshing)await refresh()
      else emit()
    }
  }
  window.quotaDeck = {
    state: async()=>snapshot(),
    subscribe: listener=>{listeners.add(listener);return()=>listeners.delete(listener)},
    weeklyView, stepWeek,
    async contextMenu(){
      const items=nativeItems(controls().model)
      try { await invoke('widget_menu',{items}) } catch { await open() }
    },
    lock, refresh, preferences:patch, openSettings:()=>open(), onAppearance:()=>{},
    configureProvider(id) {
      if(id==='glm'||knownSources.some(source=>source.id===id))return open(id)
    },
    openExtraWebsite(id) {
      if(id==='glm'){void shell('glm');return}
      const s=state.extraProviders.find(x=>x.id===id && x.hasWebsite)
      if(s) void invoke('open_extra_website',{id:s.id,revision:s.revision}).catch(()=>{})
    },
    async onDock(listener){
      if(!appWindow?.listen)return
      await appWindow.listen('quota-dock',e=>listener(e.payload))
      if(state.edgeAutoHide)await dock('configure')
    },
    expandDock(){void dock('expand')},
    moveStart(){pendingMove={armed:true, attempts:0, docked:state.edgeAutoHide}},
    resizeStart(edge){
      pendingMove=null
      if (Object.hasOwn(directions,edge)) doWindow(w=>w.startResizeDragging(directions[edge]))
    },
    gestureStep(){
      const move=pendingMove
      if(!move?.armed || state.locked || !appWindow || move.docked!==state.edgeAutoHide)return
      move.armed=false
      move.attempts++
      // Only another held pointermove can retry. Never dispatch from a late
      // Promise handler, on missing confirmation, or after a successful move.
      const request=move.docked?requestDock('drag'):appWindow.startDragging()
      void request.catch(()=>{
        if(move!==pendingMove || state.locked || move.docked!==state.edgeAutoHide)return
        if(move.attempts===1)move.armed=true
        else if(move.docked){state.storageNotice='贴边窗口操作失败';emit()}
      })
    },
    gestureEnd(){pendingMove=null},
  }
  // The Win32 sizing overlay consumes its own hover events, outside the DOM.
  void appWindow?.listen?.('quota-native-resize-hover', ({payload}) => {
    document.body.classList.toggle('native-resize-hover', payload === true)
  })?.then(() => invoke('watch_resize_hover')).catch(() => {})
  doWindow(w=>w.setAlwaysOnTop(state.alwaysOnTop),false)
  void appWindow?.listen?.('quota-action',async e=>{
    if(e.payload.endsWith(':test'))await open()
    await controls().select(e.payload)
  })?.catch(()=>{})
  // Native tray refresh uses the same path as the button; disconnected sessions stay offline.
  void appWindow?.listen?.('quota-tray-refresh', refresh)?.catch(()=>{})
  // This clock never requests fresh quotas.
  window.setInterval?.(() => {
    const p = state.preferences
    if (state.disconnected || !hasSnapshot || state.refreshing) return
    const jobs = []
    if (p.balanceChart!=='off' || (p.rateChart!=='off' && p.showRecommended && mode!=='off')) jobs.push(replot())
    if (extraPlots.size && p.rateChart!=='off' && p.showRecommended) jobs.push(replotSuppliers())
    if (jobs.length) void Promise.all(jobs).then(emit)
  },60000)
  dark.addEventListener('change',emit)
  note.hidden=true
  // Fixture data is available only on an explicit native smoke launch.
  window.addEventListener('DOMContentLoaded', async () => {
    if(!invoke||liveEpoch)return
    const smokeMode=await invoke('smoke_test').catch(()=>null)
    if (smokeMode===null) {
      state.storageNotice='无法校验启动模式，已保持断开'
      emit()
      return
    }
    if(!smokeMode) {
      version=await window.__TAURI__.app?.getVersion?.().catch(()=>null) || version
      await loadSources()
      emit()
      if(!liveEpoch&&state.disconnected)await toggleLive()
      return
    }
    state.demo = true
    state.preferences.visible = ['glm','codex']
    live.disabled = true
    await refresh()
    requestAnimationFrame(() => {
      if (document.getElementById('cards').children.length === 2)
        void invoke('renderer_ready').catch(()=>{})
    })
  })
})()
