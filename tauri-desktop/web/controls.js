'use strict'
// The settings page and tray consume one menu tree. Only opaque action IDs
// cross window boundaries. Rebuild before dispatch to recheck current state.
window.quotaControls = function (host) {
  const { state:s, patch, displayFor, setDisplay, modes, setMode, open, shell, refresh, interval, top, lock }=host
  const { THEMES, CHART_HEIGHTS, DAILY_USAGE_MODES, FONT_SIZES, CARD_OPACITIES,
    TUNING_RANGES, APPEARANCE_RANGES, appearanceValues }=window.QdPrefs
  const actions=new Map()
  const item=(id,label,fn,enabled=true)=>{ if(enabled) actions.set(id,fn); return {key:id,id,label,enabled} }
  const group=(id,label,children)=>({id,label,children,enabled:true})
  const check=(id,label,checked,fn,enabled=true)=>({...item(id,label,fn,enabled),type:'checkbox',checked})
  const toggle=(key,label)=>check(key,label,s.preferences[key],()=>patch({[key]:!s.preferences[key]}))
  const radios=(key,values,value,fn)=>Object.entries(values).map(([id,label])=>({
    ...item(key+':'+id,label,()=>fn(id)),id,type:'radio',checked:id===String(value)
  }))
  const choose=(id,label,values)=>group(id,label,radios(id,values,s.preferences[id],v=>patch({[id]:v})))
  const named=items=>Object.fromEntries(Object.entries(items).map(([id,p])=>[id,p.label]))
  const p=s.preferences, mode=host.mode, tuning=host.tuning
  const ids=[['glm','GLM Coding Plan'],['codex','OpenAI Codex'],...host.sources.map(x=>[x.id,x.name])]
  const visible=(id,label)=>check('visible-'+id,label,p.visible.includes(id),()=>patch({
    visible:p.visible.includes(id)?p.visible.filter(k=>k!==id):[...p.visible,id]
  }),!p.visible.includes(id)||p.visible.length>1)
  const statuses={}
  for(const [id] of ids) {
    const provider=s.providers[id]
    const source=host.sources.find(x=>x.id===id)
    const error=provider?.error
    statuses[id]=error ? {kind:'error',text:/401|认证/.test(error)?'认证失败':/密钥|Key/.test(error)?'请检查 API Key':
      /429/.test(error)?'请求过于频繁':/超时/.test(error)?'请求超时':/登录/.test(error)?'请重新登录':'查询失败，请检查配置'} :
      provider?.data ? {kind:'ok',text:'已连接',updated:provider.dataAt?window.QuotaFormat.formatClock(provider.dataAt):null} :
      source?.needsReview?{kind:'error',text:'请核对地址并重新授权'}:
      {kind:'idle',text:source&&!source.saved?'待授权':s.disconnected?'未连接':s.refreshing?'连接中…':'等待刷新'}
  }
  const notices=[s.configNotice,s.historyNotice,s.chartNotice,s.storageNotice].filter(Boolean)
  for(const [id,label] of [['glm','GLM'],['codex','Codex']]){
    const error=s.providers[id]?.error
    if(typeof error!=='string'||!error||(id==='glm'&&window.QuotaFormat.isGlmKeyError(error)))continue
    notices.push(label+'：'+(error.length>48?error.slice(0,48)+'…':error))
  }
  const items=[
    s.disconnected?{...item('connect','连接',host.connect,!s.demo&&!s.refreshing),id:'refresh'}:
      item('refresh','立即刷新',refresh,!s.refreshing),
    group('interval','刷新间隔',radios('interval',Object.fromEntries([1,5,10,30].map(n=>[n,n+' 分钟'])),s.intervalMinutes,id=>interval(Number(id)))),
    group('visible','显示供应商',ids.map(([id,label])=>visible(id,label))),
    group('codex','Codex',[{...visible('codex','显示'),id:'codexVisible'},toggle('codexDaily','按天显示'),group('weeklyView','周视图',radios('weeklyView',{week:'整周视图',untilExpiry:'券前视图'},s.weeklyView,host.weeklyView)),
      ...host.early.actions(item,()=>shell('show')),
      item('weeklyReport','用量历史与导出…',host.weeklyReport,!s.disconnected&&!s.refreshing&&host.hasSnapshot)]),
    group('extra','额外供应商',[
      group('provider-codex','OpenAI Codex',[
        {...item('codex:configure',s.observer?'请在采集端设置网络':'网络设置',()=>open('codex'),!s.observer),id:'configure'}
      ]),
      item('openConfig','打开配置文件',()=>shell('config')),
      ...[{id:'glm',name:'GLM Coding Plan'},...host.sources].map(source=>{
        const {id,name}=source
        const option=(key,label,fn,enabled)=>({...item(id+':'+key,label,fn,enabled),id:key})
        const view=displayFor(source)
        const plots=host.plots.get(id)??[]
        const hasCycle=plots.some(plot=>plot.naturalDay)
        const natural=host.overrides.get(id)?.naturalDay===true || !hasCycle
        const weekly=!natural && plots.some(plot=>plot.naturalDay && plot.end-plot.start===7*86400000)
        const period=(key,label,active,enabled)=>({
          ...option('period:'+key,label,()=>setDisplay(source,'naturalDay',key==='day'),enabled),
          type:'radio',checked:active
        })
        return group('provider-'+id,name,[
          option('configure',id==='glm'?'配置 API':'配置 API 与管理',()=>open(id)),
          ...(source.loopback ? [] : [option('network',s.observer?'请在采集端设置网络':'网络设置',()=>open({
            id,name,revision:source.revision??'',authorized:id==='glm'||(source.saved&&!source.needsReview)
          }),!s.observer)]),
          option('test',s.observer?'请在采集端测试连接':'测试连接',()=>host.test(source),!s.observer&&!s.refreshing&&(id==='glm'||source.saved)),
          ...(id==='glm'?[toggle('showMcp','显示 MCP')]:[
            group('chartPeriod','图表周期',[
              period('cycle','重置周期',!natural,hasCycle),
              period('day','自然日',natural,true)
            ]),
            check(id+':daily',weekly?'按天分隔':'按天分隔（仅限周重置图）',
              weekly && view.daily,()=>setDisplay(source,'daily',!view.daily),weekly),
            ...[['balance','余额线'],['rate','消耗线']].map(([key,label])=>
              check(id+':'+key,label,view[key],()=>setDisplay(source,key,!view[key]))),
            option('reset','恢复视图默认设置',()=>setDisplay(source,null),host.overrides.has(id))
          ])
        ])
      })
    ]),
    group('appearance','外观',[choose('theme','主题',THEMES),choose('fontSize','字号',named(FONT_SIZES)),choose('cardOpacity','卡片不透明度',named(CARD_OPACITIES)),
      group('barMode','额度进度条',radios('barMode',{used:'用量模式',remaining:'余量模式'},p.showRemaining?'remaining':'used',mode=>patch({showRemaining:mode==='remaining'})))]),
    group('balanceChart','余额趋势图',[
      ...radios('balanceChart',CHART_HEIGHTS,p.balanceChart,balanceChart=>patch({balanceChart})),toggle('showForecast','余额预测线'),
      check('backfill','回溯到 100%',s.balanceBackfill,()=>host.displayOption('balanceBackfill',!s.balanceBackfill))
    ]),
    group('rateChart','消耗速率图',[
      ...radios('rateChart',CHART_HEIGHTS,p.rateChart,rateChart=>patch({rateChart})),
      group('rateMode','消耗预测线',radios('rateMode',modes,mode,setMode)),
      ...(mode==='adaptive'?[
        check('showUsageAdvice','展示用量建议',tuning.showUsageAdvice,()=>host.adjust('showUsageAdvice',!tuning.showUsageAdvice)),
        check('creditDeadline','周额度优先在重置券到期前用完',tuning.creditDeadline,()=>host.adjust('creditDeadline',!tuning.creditDeadline))]:[]),
      choose('dailyUsageMode','每日消耗量',DAILY_USAGE_MODES),toggle('rateLogScale','对数坐标')
    ]),
    group('window','窗口',[
      check('floatingFooter','状态栏悬浮显示',s.floatingFooter,()=>host.displayOption('floatingFooter',!s.floatingFooter)),
      check('locked','锁定窗口',s.locked,()=>{lock(!s.locked);shell('show')}),
      check('edgeAutoHide','贴边自动隐藏',s.edgeAutoHide,()=>host.displayOption('edgeAutoHide',!s.edgeAutoHide)),
      ...(s.edgeAutoHide?[
        group('edgeDirection','贴边消耗方向',radios('edgeDirection',{forward:'向上 / 向右',reverse:'向下 / 向左'},
          s.edgeReverse?'reverse':'forward',id=>host.displayOption('edgeReverse',id==='reverse'))),
        group('edgeTheme','贴边条主题',radios('edgeTheme',{standard:'标准',power:'红警电量管'},
          s.edgePower?'power':'standard',id=>host.displayOption('edgePower',id==='power'))),
        {id:'edgeLength',label:'贴边条长度',settingsOnly:true}
      ]:[]),
      check('alwaysOnTop','始终置顶',s.alwaysOnTop,()=>top(!s.alwaysOnTop)),
      item('layout','重置窗口布局',()=>{lock(false);shell('reset')})
    ]),
    item('addSource','新增供应商',()=>open('@new')),
    item('inherit','沿用原版显示设置',host.inherit),
    item('settings','设置…',()=>open()),
    ...notices.map(label=>({label,enabled:false})),
    item('hide','隐藏窗口',()=>shell('hide')),
    item('quit','退出',()=>shell('quit'))
  ]
  const model={items,statuses,refreshing:s.refreshing,theme:s.resolvedTheme,
    ...host.view,version:host.version,repositoryUrl:'https://github.com/Moyf/quota-deck',
    appearance:{...appearanceValues(p),edgeLength:host.edgeLength},
    ranges:{...APPEARANCE_RANGES,cardOpacity:{...APPEARANCE_RANGES.cardOpacity,sliderStep:5},edgeLength:{initial:Math.max(96,host.edgeMin),min:host.edgeMin,max:Number.MAX_SAFE_INTEGER,sliderMax:400,unit:'px',
      hint:'左右贴边时调节高度，上下贴边时调节宽度。可以输入超过 400 的整数，实际长度不超过屏幕工作区。'}},tuning,
    tuningRanges:{...TUNING_RANGES,deadlineMinutes:{label:'临期平顶时长',initial:60,min:5,max:360,unit:'分钟'}}}
  return {model,select:key=>actions.get(key)?.()}
}
