const assert=require('node:assert/strict')
const fs=require('node:fs')
const vm=require('node:vm')
const { execFileSync }=require('node:child_process')
const { test }=require('node:test')
const path=require('node:path')
const cwd=path.resolve(__dirname,'..')
execFileSync(process.execPath,['prepare.mjs'],{cwd})
const read=file=>fs.readFileSync(path.join(cwd,file),'utf8')
const { buildSeries }=require('../../desktop/quota-history.cjs')
const { samplesFrom }=require('../../desktop/quota-history.cjs')
const HOUR=3600000
function mock(response,storage=new Map()) {
  const calls=[],trays=[],timers=new Map(),native=new Map()
  const element=()=>({value:"",children:[],events:{},dataset:{},click(){return this.events.click?.()},append(...a){this.children.push(...a)},prepend(x){this.children.unshift(x)},
    querySelectorAll(){return []},focus(){},replaceChildren(){this.children=[]},showModal(){this.open=true},close(){this.open=false},setAttribute(){},addEventListener(name,cb){this.events[name]=cb}})
  const footer=element(),surface=element()
  const classes=new Set()
  const body=Object.assign(element(),{classList:{toggle:(name,active)=>active?classes.add(name):classes.delete(name)}})
  const document={body,createElement:element,querySelector:()=>footer,getElementById:()=>surface}
  const events = new Map()
  const peers=[],messages=[]
  class BroadcastChannel {
    constructor(){peers.push(this)}
    postMessage(data) {
      messages.push(structuredClone(data))
      for(const peer of peers)if(peer!==this)peer.onmessage?.({data:structuredClone(data)})
    }
  }
  const fakeWindow={BroadcastChannel,addEventListener(name,fn){events.set(name,fn)},requestAnimationFrame:fn=>fn(),__TAURI__:{core:{async invoke(name,args){if(name==='sync_tray'){trays.push(args);return}if(name==='open_settings'||name==='watch_resize_hover')return;calls.push([name,args]);return response(name,args)}},
    window:{getCurrentWindow:()=>({setAlwaysOnTop:async()=>{},startResizeDragging:async direction=>{calls.push(["native_resize",direction])},listen:async(name,cb)=>{native.set(name,cb)}})}}}
  const globals={window:fakeWindow,document,structuredClone,matchMedia:()=>({matches:true,addEventListener(){}}),
    localStorage:{getItem:k=>storage.get(k)??null,setItem:(k,v)=>storage.set(k,v)},setTimeout:(f,t)=>{timers.set(f,t);return f},
    clearTimeout:f=>timers.delete(f),console}
  Object.assign(fakeWindow,globals)
  const context=vm.createContext(fakeWindow)
  for (const file of ['dist/quota-format.js','dist/upstream.js','dist/controls.js','dist/bridge.js','dist/settings-bridge.js']) vm.runInContext(read(file),context)
  return { classes,settings:fakeWindow.settings,messages, events, surface, bridge:fakeWindow.quotaDeck,live:footer.children[0],calls,trays,storage,timers,native,dialog:document.body.children[0] }
}
test('startup connects once even after the preview stored an offline default',async()=>{
  const response=name=>name==='smoke_test'?false:name==='list_electron_sources'?[]:name==='refresh'?{providers:{}}:assert.fail(name)
  const online=mock(response,new Map([['quota-deck-rust-display-v1',JSON.stringify({autoConnect:false,connectOnStartup:false})]]))
  await online.events.get('DOMContentLoaded')()
  await online.events.get('DOMContentLoaded')()
  assert.equal((await online.bridge.state()).disconnected,false)
  assert.equal(online.calls.filter(([name])=>name==='refresh').length,1)
})

test('chart settings stay in Settings and do not appear in the context menu',async()=>{
  const {bridge,calls,settings,trays}=mock(name=>{
    if(name==='widget_menu')return
    if(name==='glm_key_status')return {supported:false}
    assert.fail(name)
  })
  const model=await settings.read()
  assert.ok(model.items.some(item=>item.id==='balanceChart'))
  assert.ok(model.items.some(item=>item.id==='rateChart'))
  assert.ok(!model.items.find(item=>item.id==='window').children.some(item=>item.id==='autoConnect'))
  await bridge.contextMenu()
  const ids=calls.find(([name])=>name==='widget_menu')[1].items.map(item=>item.id)
  assert.ok(ids.includes('settings'))
  assert.ok(!ids.includes('balanceChart'))
  assert.ok(!ids.includes('rateChart'))
  if(trays.length)assert.ok(!trays.at(-1).items.some(item=>['balanceChart','rateChart'].includes(item.id)))
})

test('GLM is hidden by default, old preview defaults are updated and explicit new choices survive',async()=>{
  for(const saved of [{},{preferences:{visible:['glm','codex']}},{visibilityDefaultsV2:true,preferences:{visible:['codex']}}]){
    const {bridge}=mock(()=>[],new Map([['quota-deck-rust-display-v1',JSON.stringify(saved)]]))
    assert.deepEqual((await bridge.state()).preferences.visible,['codex'])
  }
  const {bridge}=mock(()=>[],new Map([['quota-deck-rust-display-v1',JSON.stringify({visibilityDefaultsV2:true,preferences:{visible:['glm','codex']}})]]))
  assert.deepEqual((await bridge.state()).preferences.visible,['glm','codex'])
})

test('opacity slider steps by five while explicit percent values keep unit precision',async()=>{
  const {bridge,settings}=mock(name=>name==='glm_key_status'?{supported:false}:assert.fail(name))
  const model=await settings.read()
  assert.equal(model.ranges.cardOpacity.sliderStep,5)
  assert.equal(model.ranges.cardOpacity.step??1,1)
  settings.adjust('cardOpacity',83)
  assert.equal((await bridge.state()).preferences.cardOpacity,83)
  assert.ok(read('dist/settings.js').includes('input === slider ? (spec.sliderStep ?? step) : step'))
})

test('failed startup-mode verification never falls through to a live refresh',async()=>{
  const {bridge,events,calls}=mock(()=>{throw Error('unavailable')})
  await events.get('DOMContentLoaded')()
  assert.equal((await bridge.state()).disconnected,true)
  assert.deepEqual(calls.map(([name])=>name),['smoke_test'])
})

test('before startup there are no fabricated quotas or premature requests',async()=>{
  const {bridge,calls}=mock(()=>assert.fail('network'))
  const s=await bridge.state()
  assert.equal(s.demo,false)
  assert.equal(s.disconnected,true)
  assert.deepEqual(Object.keys(s.providers),[])
  await bridge.refresh()
  assert.equal(calls.length,0)
  bridge.preferences({theme:'light',collapse:{codex:true},visible:[]})
  assert.equal((await bridge.state()).resolvedTheme,'light')
  assert.deepEqual((await bridge.state()).preferences.visible,['codex'])
})
test('manual connection works and stale charts clear after failed refresh',async()=>{
  let fails=false
  const n=Date.now(),w={id:'primary_window',resetAt:n+HOUR*3,periodMs:HOUR*5,usedPercent:40}
  const rows=[1,2].map(i=>({provider:'codex',timestampMs:n-i*60000,sampleIntervalMs:300000,data:{windows:[{...w,usedPercent:40-i}]}})).reverse()
  const {bridge,live,calls,storage,timers}=mock(name=>{
    if (name==='codex_charts') return [buildSeries(rows.flatMap(samplesFrom),w,false)]
    if(fails)throw Error('offline')
    return structuredClone({providers:{codex:{data:{windows:[w],creditExpiries:['2030-01-01T00:00:00Z','invalid']}}}})
  })
  bridge.preferences({balanceChart:'medium'})
  await live.events.click()
  const s=await bridge.state()
  assert.equal(s.demo,false)
  assert.equal(calls[0][0],'refresh')
  assert.equal(calls[0][1].intervalMinutes,5)
  assert.equal(timers.size,1)
  assert.deepEqual(s.providers.codex.data.creditExpiries,[Date.parse('2030-01-01T00:00:00Z'),null])
  assert.deepEqual(s.charts,[buildSeries(rows.flatMap(samplesFrom),w,false)])
  assert.ok(storage.size)
  fails=true
  await bridge.refresh()
  assert.equal((await bridge.state()).providers.codex.data,null)
  assert.deepEqual((await bridge.state()).charts,[])
  await live.events.click()
  assert.equal((await bridge.state()).disconnected,true)
  assert.equal(timers.size,0)
})

test('forecast and range changes keep the last completed charts until the latest result arrives', async()=>{
  const results=[]
  const {bridge,live}=mock(name=>{
    if(name==='codex_charts')return results.length===0
      ? (results.push(null),[{id:'original'}])
      : new Promise(resolve=>results.push(resolve))
    if(name==='refresh')return {providers:{}}
    return []
  })
  bridge.preferences({rateChart:'medium',balanceChart:'low'})
  await live.events.click()
  const frames=[]
  bridge.subscribe(s=>frames.push(s.charts.map(chart=>chart.id).join()))
  bridge.preferences({showRecommended:false})
  bridge.preferences({showLastWeek:true})
  assert.equal((await bridge.state()).charts[0].id,'original')
  results[2]([{id:'latest'}])
  await tick()
  results[1]([{id:'obsolete'}])
  await tick()
  assert.equal((await bridge.state()).charts[0].id,'latest')
  assert.ok(frames.length && frames.every(id=>['original','latest'].includes(id)))
})

test('switching between enabled chart heights never blanks or recomputes the current chart',async()=>{
  const {bridge,live,calls}=mock(name=>name==='codex_charts'?[{id:'week'}]:name==='refresh'?{providers:{}}:[])
  bridge.preferences({balanceChart:'low'})
  await live.events.click()
  const frames=[]
  bridge.subscribe(s=>frames.push(s.charts.length))
  for(const height of ['high','medium','low'])bridge.preferences({balanceChart:height})
  assert.ok(frames.length && frames.every(Boolean))
  assert.equal(calls.filter(([name])=>name==='codex_charts').length,1)
})

test('Windows tray refresh reuses widget refresh without connecting a disconnected session',async()=>{
  const {bridge,live,calls,native}=mock(()=>({providers:{},history:[]}))
  const refresh=native.get('quota-tray-refresh')
  assert.ok(refresh)
  await refresh()
  assert.equal(calls.length,0)
  await live.events.click()
  await refresh()
  assert.equal((await bridge.state()).disconnected,false)
  assert.deepEqual(calls.map(c=>c[0]),['refresh','list_electron_sources','refresh','list_electron_sources'])
})

const tick=()=>new Promise(resolve=>setImmediate(resolve))
const all = el => [el,...(el.children??[]).filter(x=>typeof x==='object').flatMap(all)]
const label = (dialog,text) => all(dialog).find(n=>n.textContent===text)
test('read-only display inheritance applies safe preferences without connecting',async()=>{
  const {bridge,calls,settings}=mock(name=>{
    if(name==='glm_key_status') return {supported:true,environment:false,saved:false}
    if(name==='read_electron_display') return {preferences:{theme:'light',order:['codex','glm']},locked:true,intervalMinutes:15}
    assert.fail(name)
  })
  await settings.read()
  settings.select('inherit')
  await tick()
  const state=await bridge.state()
  assert.equal(state.disconnected,true)
  assert.equal(state.locked,true)
  assert.equal(state.intervalMinutes,15)
  assert.equal(state.preferences.theme,'light')
  assert.deepEqual(state.preferences.order,['codex','glm'])
  assert.ok(!calls.some(c=>c[0]==='refresh'))
})
test('GLM key entry is one-way and never appears in widget state or saved layout',async()=>{
  const {bridge,calls,storage,dialog,settings,messages}=mock(name=>{
    if(name==='glm_key_status') return {supported:true,environment:false,saved:true}
    if(name==='save_glm_key') return undefined
    assert.fail(name)
  })
  await settings.read()
  settings.select('glm:configure')
  await tick()
  const input=all(dialog).find(n=>n.type==='password')
  input.value='synthetic-only'
  await label(dialog,'保存 GLM Key').events.click()
  assert.equal(input.value,'')
  assert.ok(calls.some(([n,a])=>n==='save_glm_key' && a.key==='synthetic-only'))
  assert.ok(!JSON.stringify(messages).includes('synthetic-only'))
  assert.ok(!JSON.stringify(await bridge.state()).includes('synthetic-only'))
  assert.ok(!JSON.stringify([...storage.values()]).includes('synthetic-only'))
})
test('custom source has explicit consent, timed refresh and per-provider in-memory history',async()=>{
  let saved=false, at=Date.now()-HOUR
  const meta={id:'example',name:'Example',url:'https://example.org/usage',revision:'rev',display:{balance:true,rate:true}}
  const {bridge,calls,dialog,live,storage,timers,settings,events}=mock((name,args)=>{
    if(name==='smoke_test')return false
    if(name==='refresh')return {providers:{}}
    if(name==='clear_charts')return
    if(name==='list_electron_sources') return [{...meta,saved}]
    if(name==='inspect_extra_source') return {source:meta,addresses:['8.8.8.8'],header:'Authorization',binding:'binding'}
    if(name==='authorize_extra_source') { assert.equal(args.key,'synthetic-extra');assert.equal(args.binding,'binding');saved=true;return }
    if(name==='clear_extra_source') {saved=false;return}
    if(name==='codex_charts') return []
    if(name==='supplier_charts') return {example:[{id:'primary',smoothed:args.smoothMinutes}]}
    if(name==='refresh_extra_source') {
      at+=5*60000
      assert.equal(saved,true);assert.equal(args.revision,'rev');assert.ok(!Object.hasOwn(args,'key'))
      assert.equal(args.showBalance, true)
      assert.equal(args.showRate, true)
      const points = calls.filter(([n])=>n==='refresh_extra_source').map((_,i)=>[at,69-i])
      return {source:meta,charts:[{id:'primary',balance:[points]}],provider:{data:{windows:[{id:'primary',usedPercent:30+calls.filter(c=>c[0]==='refresh_extra_source').length,
        resetAt:Date.now()+HOUR,periodMs:5*HOUR}]},dataAt:at}}
    }
    assert.fail(name)
  })
  await events.get('DOMContentLoaded')()
  await live.events.click()
  await settings.read()
  settings.select('example:configure')
  await tick()
  assert.equal(calls.filter(([n])=>n==='refresh_extra_source').length,0)
  assert.equal(label(dialog,'保存并授权').disabled,true)
  await label(dialog,'核对地址').events.click()
  const input=all(dialog).filter(n=>n.type==='password').at(-1)
  input.value='synthetic-extra'
  await label(dialog,'保存并授权').events.click()
  assert.equal(input.value,'')
  assert.equal(calls.filter(([n])=>n==='refresh_extra_source').length,0)
  await live.events.click()
  assert.ok((await bridge.state()).providers.example.data)
  bridge.preferences({balanceChart:'medium'})
  await new Promise(resolve=>setImmediate(resolve))
  assert.equal((await bridge.state()).extraCharts.example[0].smoothed,20)
  assert.equal(calls.filter(([n])=>n==='refresh_extra_source').length,1)
  const timer=[...timers.keys()][0]
  await timer()
  const plots=(await bridge.state()).extraCharts.example
  assert.equal(plots[0].balance[0].length,2)
  assert.ok(!JSON.stringify(await bridge.state()).includes('synthetic-extra'))
  assert.ok(!JSON.stringify([...storage.values()]).includes('synthetic-extra'))
  settings.select('example:configure')
  await tick()
  await label(dialog,'忘记 Key').events.click()
  await tick()
  assert.equal((await bridge.state()).providers.example.needsAuthorization,true)
  assert.deepEqual(Array.from((await bridge.state()).extraCharts.example??[]),[])
  assert.equal(saved,false)
})

test('native chart changes stay offline and stale replies cannot replace a newer view', async()=>{
  let release
  const {bridge,live,calls,settings}=mock((name,args)=>{
    if(name==='refresh') return {providers:{}}
    if(name==='glm_key_status') return {supported:false}
    if(name==='list_electron_sources') return []
    if(name==='codex_charts') {
      if(args.previous) return new Promise(resolve=>{release=resolve})
      return [{id:'week',mode:args.mode}]
    }
    assert.fail(name)
  })
  bridge.preferences({rateChart:'medium'})
  await live.events.click()
  const model=await settings.read()
  const chart=model.items.find(x=>x.id==='rateChart')
  assert.deepEqual(chart.children.find(x=>x.id==='rateMode').children.map(x=>x.id),['off','daily','advanced','adaptive'])
  settings.select('rateMode:adaptive')
  settings.adjust('deadlineMinutes',90)
  assert.equal(calls.at(-1)[1].weighted.deadlineMinutes,90)
  assert.equal(calls.at(-1)[1].weighted.halfLifeDays,3)
  bridge.preferences({showLastWeek:true})
  bridge.preferences({showLastWeek:false})
  release([{id:'old'}])
  await new Promise(resolve=>setImmediate(resolve))
  assert.deepEqual((await bridge.state()).charts,[{id:'week',mode:'adaptive'}])
  assert.equal(calls.filter(([n])=>n==='refresh').length,1)
  assert.ok(!read('dist/upstream.js').includes('function hourlyRates('))
  assert.ok(!read('dist/renderer.js').includes('format.predictedRates('))
  new vm.Script(read('dist/renderer.js'))
})

test('only the explicit native smoke launch renders synthetic cards', async()=>{
  const {events, surface, bridge, calls} = mock(name=>name==='smoke_test')
  surface.children=[{},{}]
  await events.get('DOMContentLoaded')()
  const state=await bridge.state()
  assert.equal(state.demo,true)
  assert.deepEqual(Object.keys(state.providers).sort(),['codex','glm'])
  assert.deepEqual(calls.map(([name])=>name),['smoke_test','renderer_ready'])
})

test('upstream pages and new source form stay local until explicitly authorized',async()=>{
  const {settings,dialog,calls,bridge}=mock((name,args)=>{
    if(name==='list_electron_sources')return []
    if(name==='add_source'){
      assert.equal(args.draft.primary.used,'data.used')
      assert.equal(args.draft.weekly,null)
      assert.equal(args.draft.monthly,null)
      assert.ok(!('key' in args.draft))
      return {id:'example'}
    }
    assert.fail(name)
  })
  await settings.read()
  settings.select('addSource')
  await tick()
  const fields=all(dialog).filter(el=>el.type==='text')
  fields[0].value='Example';fields[1].value='https://example.org/usage';fields[2].value='data.used'
  await label(dialog,'保存并核对').events.click()
  await tick()
  assert.equal(label(dialog,'保存并授权').disabled,true)
  assert.ok(calls.every(([n])=>['add_source','list_electron_sources'].includes(n)))
  assert.equal((await bridge.state()).disconnected,true)
  for(const file of ['dist/settings.js','dist/renderer.js'])new vm.Script(read(file))
  assert.ok(read('dist/settings.html').includes('settings-bridge.js'))
  assert.equal(read('dist/quota.css'),read('../desktop/quota.css'))
  assert.equal(read('dist/settings.css'),read('../desktop/settings.css'))
})

test('custom editor preserves enabled windows, drops consent and confirms deletion at the current revision',async()=>{
  const source={id:'new',name:'Example',url:'https://example.org/usage',revision:'first',saved:true}
  const primary={used:'data.used',limit:'data.limit',reset:'data.reset',hours:'5'}
  const weekly={...primary,used:'week.0.used',hours:'168'}
  let removed=false
  const {settings,dialog,calls,events,messages,live}=mock(name=>{
    if(name==='smoke_test')return false
    if(name==='refresh')return {providers:{}}
    if(name==='clear_charts')return
    if(name==='list_electron_sources')return removed?[]:[{...source}]
    if(name==='inspect_extra_source')return {source,addresses:['192.0.2.1'],header:'X-API-Key',binding:'binding'}
    if(name==='source_draft')return {name:source.name,url:source.url,header:'api',primary,weekly,monthly:null}
    if(name==='edit_source'){source.revision='second';source.saved=false;return}
    if(name==='delete_source'){removed=true;return}
    assert.fail(name)
  })
  await events.get('DOMContentLoaded')()
  await live.events.click()
  await settings.read()
  settings.select('new:configure')
  await tick()
  const click=text=>label(dialog,text).events.click()
  await click('核对地址')
  const key=all(dialog).find(el=>el.type==='password')
  key.value='synthetic-unused'
  await click('编辑配置')
  assert.equal(key.value,'')
  assert.ok(!all(dialog).some(el=>el.type==='password'))
  const monthly=label(dialog,'启用月额度').children[0]
  assert.equal(label(dialog,'启用周额度').children[0].checked,true)
  assert.equal(monthly.checked,false)
  monthly.checked=true
  monthly.events.change()
  all(dialog).filter(el=>el.textContent==='已用字段')[2].children[0].value='month.used'
  label(dialog,'HTTPS 接口').children[0].value='https://other.example.org/quota'
  await click('保存配置')
  const edit=calls.find(([name])=>name==='edit_source')[1]
  assert.deepEqual(structuredClone(edit),{id:'new',revision:'first',draft:{
    name:'Example',url:'https://other.example.org/quota',header:'api',primary,weekly,
    monthly:{used:'month.used',limit:'',reset:'',hours:''}
  }})
  assert.equal(label(dialog,'保存并授权').disabled,true)
  assert.ok(!JSON.stringify(messages).includes('synthetic-unused'))
  assert.ok(!JSON.stringify(calls).includes('synthetic-unused'))
  await click('删除供应商')
  await click('取消')
  assert.equal(removed,false)
  await click('删除供应商')
  assert.equal(removed,false)
  await click('确认删除并忘记 Key')
  assert.equal(removed,true)
  assert.deepEqual(structuredClone(calls.find(([name])=>name==='delete_source')[1]),{id:'new',revision:'second'})
  assert.equal(dialog.open,false)
  assert.equal(messages.filter(m=>m.type==='changed'&&m.value==='new').length,2)
})

test('widget and tray select the same week range without refreshing or replacing week data',async()=>{
  const {bridge,live,calls,settings,native,storage}=mock((name,args)=>{
    if (name==='refresh') return {providers:{}}
    if (name==='list_electron_sources') return []
    if (name==='codex_charts') return [{id:'week',previous:args.previous}]
    if (name==='widget_menu'||name==='open_weekly_report') return
    assert.fail(name)
  })
  bridge.preferences({balanceChart:'medium'})
  await live.events.click()
  const before=await bridge.state()
  await bridge.contextMenu()
  const menu=calls.at(-1)[1].items
  const choices=menu.find(i=>i.id==='codex').children.find(c=>c.id==='weeklyView')
  assert.equal(choices.children[0].checked,true)
  await native.get('quota-action')({payload:'weeklyView:untilExpiry'})
  assert.equal((await bridge.state()).weeklyView,'untilExpiry')
  assert.equal(JSON.parse([...storage.values()][0]).weeklyView,'untilExpiry')
  bridge.weeklyView('week')
  assert.equal((await bridge.state()).weeklyView,'week')
  await native.get('quota-action')({payload:'weeklyReport'})
  assert.equal(calls.at(-1)[0],'open_weekly_report')
  assert.deepEqual((await bridge.state()).charts,before.charts)
  assert.equal(calls.filter(([name])=>name==='refresh').length,1)
  assert.equal(calls.filter(([name])=>name==='codex_charts').length,1)
})

test('weekly display toggle persists beside the separate report and replots locally',async()=>{
  const {native,settings,storage,live,calls,bridge}=mock((name,args)=>{
    if(name==='refresh')return {providers:{}}
    if(name==='list_electron_sources')return []
    if(name==='codex_charts')return [{lastWeek:args.previous}]
    assert.fail(name)
  })
  const codex=(await settings.read()).items.find(i=>i.id==='codex').children
  assert.equal(codex.find(i=>i.id==='showLastWeek').checked,false)
  assert.ok(codex.some(i=>i.id==='weeklyReport'))
  await live.events.click()
  await native.get('quota-action')({payload:'showLastWeek'})
  await tick()
  assert.equal((await bridge.state()).charts[0].lastWeek,true)
  assert.equal(calls.filter(([name])=>name==='refresh').length,1)
  const restarted=mock(()=>assert.fail('network'),storage)
  assert.equal((await restarted.bridge.state()).preferences.showLastWeek,true)
})

test('explicit tray connect reports configuration failures and clears notices on recovery',async()=>{
  let broken=true
  const {native,settings,trays,bridge,calls}=mock(name=>{
    if(name==='refresh')return broken?{providers:{codex:{error:'请重新登录'}},historyNotice:'历史不可用'}:{providers:{}}
    if(name==='list_electron_sources'){
      if(broken)throw new Error('synthetic detail')
      return [{id:'custom',name:'Example',saved:false,needsReview:true}]
    }
    if(name==='widget_menu')return
    assert.fail(name)
  })
  assert.equal((await settings.read()).items.find(i=>i.id==='refresh').label,'连接')
  assert.equal(calls.length,0)
  await native.get('quota-action')({payload:'refresh'})
  assert.equal(calls.length,0)
  await native.get('quota-action')({payload:'connect'})
  await tick()
  await bridge.contextMenu()
  for(const {items} of [trays.at(-1),calls.at(-1)[1]]){
    const text=items.filter(i=>!i.enabled&&!i.id).map(i=>i.label).join(' ')
    assert.match(text,/配置读取失败/)
    assert.match(text,/历史不可用/)
    assert.match(text,/Codex：请重新登录/)
    assert.doesNotMatch(text,/synthetic detail/)
  }
  broken=false
  await bridge.refresh()
  await tick()
  assert.deepEqual(structuredClone(trays.at(-1).items.filter(i=>!i.id)),[])
  assert.equal((await bridge.state()).configNotice,null)
})

test('generated green forecast updates independently of the gold band',()=>{
  const renderer=read('dist/renderer.js')
  const start=renderer.indexOf('section.updateForecast = now =>')
  const end=renderer.indexOf('section.updateForecast(renderTime)', start)
  assert.ok(start>=0 && end>start)
  const attrs={}
  const path={setAttribute:(k,v)=>attrs[k]=v,getAttribute:k=>attrs[k],removeAttribute:()=>{},dataset:{}}
  const section={}
  vm.runInNewContext(renderer.slice(start,end),{section,diamond:{},forecast:path,guideHit:path,
    series:{start:0,end:5*HOUR,coupon:true,projection:{start:HOUR,end:5*HOUR,remaining:10,depleted:false}},
    px:t=>t,py:v=>v,latestBalance:[HOUR,30],format:{formatNumber:String},basis:'',
    prefs:()=>({tuning:{gapFactor:1.5}}),state:{intervalMinutes:5}})
  section.updateForecast(HOUR)
  assert.match(path.dataset.tooltip,/券到期时剩余 10%/)
  assert.equal(attrs.d,'M'+HOUR+' 30 L'+5*HOUR+' 10')
})

test('followers only replot local readings and take over on the next poll',async()=>{
  let observing=true
  const {bridge,live,calls,timers}=mock(name=>{
    if(name==='refresh')return observing ? {observer:true,historyNotice:'只读跟随',
      providers:{glm:{data:{},dataAt:111}},followed:[{id:'example',name:'Example',
        revision:'r',display:{rate:true},provider:{data:{windows:[]},dataAt:123}}]} : {providers:{}}
    if(name==='supplier_charts')return {example:[]}
    if(name==='list_electron_sources')return []
  })
  await live.events.click()
  const first=await bridge.state()
  assert.equal(first.observer,true)
  assert.equal(first.fetchedAt,123)
  assert.equal(first.providers.example.dataAt,123)
  assert.ok(!calls.some(([name])=>name==='refresh_extra_source'||name==='list_electron_sources'))
  const [poll]=[...timers.entries()].find(([,ms])=>ms===30000)
  observing=false
  await poll()
  const next=await bridge.state()
  assert.equal(next.observer,false)
  assert.equal(next.providers.example,undefined)
  assert.ok(calls.some(([name])=>name==='list_electron_sources'))
  assert.equal(timers.get(poll),300000)
})

test('scheduled takeover inherits a deadline while an explicit refresh bypasses waiting',async()=>{
  const deadline = Date.now()+120000
  let seen=0
  const {bridge,live,calls,timers}=mock((name,args)=>{
    if (name==='refresh') {
      seen++
      if(seen===1)return {observer:true,providers:{}}
      if (args.automatic) return {observer:true,takeoverAt:deadline,providers:{glm:{data:{},dataAt:111}}}
      return {providers:{codex:{data:{},dataAt:222}}}
    }
    if (name==='list_electron_sources') return []
  })
  await live.events.click()
  const [poll]=[...timers.entries()].find(([,ms])=>ms===30000)
  await poll()
  assert.equal((await bridge.state()).nextRefreshAt,deadline)
  assert.equal((await bridge.state()).fetchedAt,111)
  assert.ok(!calls.some(([name])=>name==='list_electron_sources'))
  await bridge.refresh()
  const current=await bridge.state()
  assert.equal(current.observer,false)
  assert.equal(current.takeoverAt,null)
  assert.equal(current.fetchedAt,222)
  assert.deepEqual(calls.filter(([name])=>name==='refresh').map(([,args])=>args.automatic),[false,true,false])
})

test('native move survives capture loss and recovers a missing pointerup on the next press',()=>{
  const source=read('dist/renderer.js')
  const handlers=new Map()
  let ends=0
  const window={
    addEventListener:(type,fn,capture)=>handlers.set(type,{fn,capture}),
    quotaDeck:{gestureEnd(){ends++}}
  }
  const document={body:{classList:{remove(){}}}}
  const gesture=source.match(/function endWindowGesture\(\) \{[^]*?\n\}/)[0]
  const listeners=source.slice(source.indexOf("window.addEventListener('blur', () => {",source.indexOf(gesture)),
    source.indexOf("surface.addEventListener('pointerdown'",source.indexOf(gesture)))
  vm.runInNewContext(`let windowGesture={pointerId:1,target:{hasPointerCapture:()=>false}}
    ${gesture}
    ${listeners}`,{window,document})
  assert.equal(handlers.has('lostpointercapture'),false)
  const press=handlers.get('pointerdown')
  assert.equal(press.capture,true)
  press.fn({isPrimary:true,pointerId:2,button:0})
  assert.equal(ends,0)
  press.fn({isPrimary:true,pointerId:1,button:0})
  assert.equal(ends,1)
  handlers.get('pointerup').fn({pointerId:1})
  assert.equal(ends,1)
})

test('remaining mode, edge length and native actions are display-only',async()=>{
  const storage=new Map()
  const {settings,bridge,calls,native,trays}=mock(name=>{
    if(name==='dock_widget')return
    assert.fail(name)
  },storage)
  const model=await settings.read()
  assert.equal(model.appearance.edgeLength,96)
  assert.equal(model.ranges.edgeLength.sliderMax,400)
  settings.select('barMode:remaining')
  settings.select('edgeAutoHide')
  settings.adjust('edgeLength',1080)
  settings.adjust('edgeLength',42)
  await tick()
  const persisted=await mock(()=>{},storage).bridge.state()
  assert.equal(persisted.preferences.showRemaining,true)
  assert.equal(persisted.edgeAutoHide,true)
  assert.equal(persisted.edgeLength,1080)
  assert.ok(!JSON.stringify(trays.at(-1)).includes('贴边条长度'))
  let view
  await bridge.onDock(next=>{view=next})
  native.get('quota-dock')({payload:{edge:'right',folded:true,length:900}})
  assert.equal(view.folded,true)
  bridge.moveStart()
  bridge.gestureStep()
  bridge.gestureStep()
  assert.equal(calls.filter(([name,args])=>name==='dock_widget'&&args.action==='drag').length,1)
  bridge.expandDock()
  settings.select('edgeAutoHide')
  assert.equal(calls.at(-1)[1].enabled,false)
  assert.ok(calls.every(([name])=>name==='dock_widget'))
  assert.equal((await bridge.state()).disconnected,true)
})

test('native resize leaves edge attachment in place',async()=>{
  const storage=new Map([['quota-deck-rust-display-v1',JSON.stringify({edgeAutoHide:true})]])
  const {bridge,calls}=mock(()=>[],storage)
  bridge.resizeStart('e')
  await tick()
  assert.deepEqual(calls,[['native_resize','East']])
})

test('the Windows resize hover switches on the web outline without changing lock or folded rules', ()=>{
  const {native,classes}=mock(()=>[])
  const hover=native.get('quota-native-resize-hover')
  hover({payload:true})
  assert.ok(classes.has('native-resize-hover'))
  hover({payload:false})
  assert.ok(!classes.has('native-resize-hover'))
  assert.equal(read('dist/bridge.js').split("listen?.('quota-native-resize-hover'").length,2)
  assert.match(read('dist/widget-layout.css'),/body\.native-resize-hover:not\(\.locked\):not\(\.folded\) #surface/)
})

test('the footer does not expose the connection button and the mini uses card opacity',()=>{
  const {live}=mock(()=>[])
  assert.equal(live.hidden,true)
  const css=read('dist/widget-layout.css')
  assert.match(css,/#edge-tab \{ background: rgb\(var\(--panel-rgb\) \/ var\(--card-alpha\)\)/)
  assert.match(css,/#edge-tab:hover:not\(:focus-visible\) \{ border-color: var\(--card-border-hover\)/)
  assert.match(css,/#footer \.footer-button\[hidden\] \{ display: none/)
})

test('quota progress compares against used amount, and tiny daily bars get a larger hover target',()=>{
  const context={window:{}}
  vm.runInNewContext(read('dist/chart-view.js'),context)
  const {progressTooltip,dayHoverRect}=context.window.quotaCharts
  assert.equal(progressTooltip(19.9,10.1),'时间进度 20%（落后 10%）')
  assert.equal(progressTooltip(40,65),'时间进度 40%（领先 25%）')
  assert.equal(progressTooltip(40,40),'时间进度 40%（与时间进度持平）')
  assert.equal(progressTooltip(null,15),'')
  assert.equal(dayHoverRect(20,90,94).height,32)
  assert.equal(dayHoverRect(20,90,15).height,82)
  assert.equal(dayHoverRect(20,90,94).width,70)
  assert.match(read('dist/renderer.js'),/tooltipPoint = \{ x: event.clientX, y: event.clientY \}/)
  assert.match(read('dist/renderer.js'),/progressTooltip\(percent, node\.dataset\.used/)
  assert.match(read('dist/widget-layout.css'),/\.chart-daily-hit \{ fill: transparent; pointer-events: all/)
})

test('the mini tab prefers Codex weekly data and preserves time and warning level in remaining mode',()=>{
  const format=require('../../desktop/quota-format.js')
  const now=Date.UTC(2026,11,13,12)
  const week=7*format.DAY_MS
  const quota={usedPercent:92,periodMs:week,resetAt:now+week/2}
  const state={providers:{glm:{data:{tokenWindow:{usedPercent:5}}},
    codex:{data:{windows:[{usedPercent:40},quota]}}}}
  const prefs={order:['glm','codex'],visible:['glm','codex'],showRemaining:false}
  const marks=[],value={},label={}
  const meter={replaceChildren(){marks.length=0},append(n){marks.push(n)}}
  const edgeTab={dataset:{},style:{setProperty(){}},setAttribute(){},
    querySelector:s=>({'.edge-label':label,'.edge-meter':meter,'.edge-value':value})[s]}
  const source=read('dist/renderer.js')
  const fn=name=>source.match(new RegExp('function '+name+'\\([^]*?\\n}'))[0]
  const context={edgeTab,state,prefs:()=>prefs,format,el:(_,cls)=>({cls,style:{}})}
  const update=vm.runInNewContext(fn('displayPercent')+'\n'+fn('updateEdgeTab')+'\nupdateEdgeTab',context)
  update(now)
  assert.equal(value.textContent,'92%')
  assert.equal(label.textContent,'周')
  const ticks=marks.map(m=>m.style.left)
  assert.ok(ticks.length>=7)
  assert.equal(ticks.at(-1),'50%')
  prefs.showRemaining=true
  update(now)
  assert.equal(value.textContent,'8%')
  assert.equal(label.textContent,'周')
  assert.equal(edgeTab.dataset.level,'red')
  assert.deepEqual(marks.map(m=>m.style.left),ticks)
  assert.equal(quota.usedPercent,92)
})
