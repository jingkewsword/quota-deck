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
function mock(response,storage=new Map(),nativeDrag=()=>{}) {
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
    window:{getCurrentWindow:()=>({setAlwaysOnTop:async()=>{},startDragging:async()=>{calls.push(["native_drag"]);return nativeDrag()},startResizeDragging:async direction=>{calls.push(["native_resize",direction])},listen:async(name,cb)=>{native.set(name,cb)}})}}}
  const globals={window:fakeWindow,document,structuredClone,matchMedia:()=>({matches:true,addEventListener(){}}),
    localStorage:{getItem:k=>storage.get(k)??null,setItem:(k,v)=>storage.set(k,v)},setTimeout:(f,t)=>{timers.set(f,t);return f},
    clearTimeout:f=>timers.delete(f),console}
  Object.assign(fakeWindow,globals)
  const context=vm.createContext(fakeWindow)
  for (const file of ['dist/quota-format.js','dist/upstream.js','dist/controls.js','dist/bridge.js','dist/settings-bridge.js']) vm.runInContext(read(file),context)
  return { classes,settings:fakeWindow.settings,messages, events, surface, bridge:fakeWindow.quotaDeck,live:footer.children[0],calls,trays,storage,timers,native,dialog:document.body.children[0] }
}
test('loopback keeps key consent, skips proxies and distinguishes timed requests',async()=>{
  const source={id:'example-local',name:'Local',loopback:true,revision:'example',saved:true,
    url:'http://localhost:18080/usage'}
  const {events,calls,messages,timers,settings,dialog}=mock((name,args)=>{
    if(name==='smoke_test') return false
    if(name==='list_electron_sources') return [source]
    if(name==='refresh') return {providers:{}}
    if(name==='codex_charts') return []
    if(name==='refresh_extra_source') return {source,provider:{dataAt:Date.now(),data:{windows:[]}}}
    if(name==='add_source') return {id:source.id}
    assert.fail(name)
  })
  await events.get('DOMContentLoaded')()
  const model=messages.filter(m=>m.type==='model').at(-1).value
  const options=model.items.find(x=>x.id==='extra').children.find(x=>x.id==='provider-'+source.id)
  assert.ok(options.children.some(x=>x.id==='configure'))
  assert.ok(!options.children.some(x=>x.id==='network'))
  await Array.from(timers.keys())[0]()
  assert.deepEqual(calls.filter(([n])=>n==='refresh_extra_source').map(([,a])=>a.manual),[true,false])
  settings.select('addSource')
  await tick()
  const checkbox=label(dialog,'本机 HTTP 接口（仅回环直连）').children[0]
  assert.equal(checkbox.checked,false)
  checkbox.checked=true
  checkbox.events.change()
  const fields=all(dialog).filter(el=>el.type==='text')
  fields[0].value='Local';fields[1].value=source.url;fields[2].value='used'
  await label(dialog,'保存并核对').events.click()
  await tick()
  assert.equal(calls.find(([n])=>n==='add_source')[1].draft.allowLocal,true)
  assert.equal(label(dialog,'保存并授权').disabled,true)
})

test('custom chart periods switch locally; absent cycles use calendar days, not weekly dividers',async()=>{
  const source={id:'example',name:'Example',saved:true,revision:'rev',display:{balance:true,rate:true,daily:true}}
  const day={id:'primary',calendar:true,start:0,end:24*HOUR}
  const missing={...day,id:'missing'}
  let charts=[{id:'primary',start:0,end:168*HOUR,naturalDay:day},missing]
  const {bridge,events,calls,settings,storage,messages}=mock(name=>{
    if(name==='smoke_test')return false
    if(name==='refresh')return {providers:{}}
    if(name==='list_electron_sources')return [source]
    if(name==='refresh_extra_source')return {source,provider:{data:{windows:[]}},charts}
    if(name==='supplier_charts')return {example:charts}
    if(name==='codex_charts')return []
    if(name==='glm_key_status')return {supported:false}
    assert.fail(name)
  })
  const options=()=>messages.findLast(m=>m.type==='model').value.items.find(x=>x.id==='extra').children.find(x=>x.id==='provider-example').children
  const plots=async()=>(await bridge.state()).extraCharts.example
  const dailyWindows=async()=>Array.from((await bridge.state()).extraProviders.find(source=>source.id==='example').dailyWindowIds)
  await events.get('DOMContentLoaded')()
  assert.deepEqual((await plots()).map(x=>x.end),[168*HOUR,24*HOUR])
  assert.deepEqual(await dailyWindows(),['primary'])
  assert.equal((await options()).find(x=>x.id==='example:daily').enabled,true)
  settings.select('example:period:day')
  assert.deepEqual((await plots()).map(x=>x.end),[24*HOUR,24*HOUR])
  assert.equal(JSON.parse(storage.get('quota-deck-rust-display-v1')).extraDisplay.example.naturalDay,true)
  const daily=(await options()).find(x=>x.id==='example:daily')
  assert.equal(daily.enabled,false)
  assert.match(daily.label,/仅限周/)
  settings.select('example:balance')
  settings.select('example:rate')
  assert.equal((await plots()).length,0)
  assert.deepEqual(await dailyWindows(),[])
  settings.select('example:period:cycle')
  assert.deepEqual(await dailyWindows(),['primary'])
  settings.select('example:balance')
  assert.equal((await plots())[0].end,168*HOUR)
  assert.equal(calls.filter(([n])=>n==='refresh_extra_source').length,1)
  charts=[missing]
  await bridge.refresh()
  const periods=(await options()).find(x=>x.id==='chartPeriod').children
  assert.equal(periods[0].enabled,false)
  assert.equal(periods[1].checked,true)
  assert.equal((await plots())[0].calendar,true)
})

test('late replot cannot overwrite a refreshed source revision',async()=>{
  let revision='1', finish, oldPlot
  const source=id=>({id,name:id,revision:id==='other'?'1':revision,saved:true,display:{balance:true,rate:true}})
  const data=id=>({source:source(id),provider:{data:{windows:[]}},charts:[{id:'primary',sample:source(id).revision}]})
  const {bridge,events}=mock((name,arg)=>{
    if(name==='smoke_test')return false
    if(name==='refresh')return {providers:{}}
    if(name==='list_electron_sources')return ['example','other'].map(source)
    if(name==='codex_charts')return []
    if(name==='refresh_extra_source')return arg.id==='example' && revision==='2'?new Promise(r=>finish=r):data(arg.id)
    if(name==='supplier_charts')return new Promise(r=>oldPlot=r)
    assert.fail(name)
  })
  await events.get('DOMContentLoaded')()
  revision='2'
  const refresh=bridge.refresh(); await tick()
  bridge.preferences({showRecommended:false}); await tick()
  finish(data('example')); await refresh
  const sample=async()=>(await bridge.state()).extraCharts.example[0].sample
  assert.equal(await sample(),'2')
  oldPlot({example:[{id:'primary',sample:'1'}]}); await tick()
  assert.equal(await sample(),'2')
})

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
    if(name==='refresh')return {providers:{},weeklyDepth:1}
    return []
  })
  bridge.preferences({rateChart:'medium',balanceChart:'low'})
  await live.events.click()
  const frames=[]
  bridge.subscribe(s=>frames.push(s.charts.map(chart=>chart.id).join()))
  bridge.preferences({showRecommended:false})
  bridge.stepWeek(1)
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
test('card shortcuts open only known providers and failed rechecks revoke the pending review',async()=>{
  const source={id:'sample',name:'Example',url:'https://example.org/usage',revision:'one'}
  let checked=false
  const {bridge,dialog,events,messages}=mock(name=>{
    if(name==='smoke_test')return false
    if(name==='refresh')return {providers:{}}
    if(name==='list_electron_sources')return [{...source,saved:true}]
    if(name==='refresh_extra_source')return {source,provider:{data:{windows:[]}}}
    if(name==='glm_key_status')return {supported:true,saved:false}
    if(name==='inspect_extra_source'){
      if(checked)throw '供应商 DNS 查询失败'
      checked=true
      return {source,addresses:['192.0.2.1'],header:'Authorization',binding:'synthetic',private:true}
    }
    assert.fail(name)
  })
  await events.get('DOMContentLoaded')()
  await bridge.configureProvider('unknown')
  assert.ok(!messages.some(m=>m.type==='dialog'))
  await bridge.configureProvider('glm')
  assert.equal(dialog.dataset.kind,'glm')
  await bridge.configureProvider('sample')
  await tick()
  assert.equal(dialog.dataset.source,'sample')
  assert.equal(dialog.dataset.reviewed,'false')
  assert.ok(label(dialog,source.url))
  await label(dialog,'核对地址').events.click()
  assert.ok(label(dialog,'已授权'))
  assert.ok(label(dialog,'含私有地址，请确认网络可信后再输入 Key。'))
  assert.equal(dialog.dataset.reviewed,'true')
  const key=all(dialog).find(node=>node.type==='password')
  key.value='synthetic'
  await label(dialog,'重新核对').events.click()
  assert.equal(key.value,'')
  assert.equal(key.disabled,true)
  assert.equal(label(dialog,'保存并授权').disabled,true)
  assert.equal(dialog.dataset.reviewed,'false')
  assert.ok(label(dialog,'供应商 DNS 查询失败'))
})

test('supplier line toggles restore cached plots, even across a refresh while hidden',async()=>{
  const source={id:'example',name:'Example',revision:'r',saved:true,display:{balance:true,rate:true}}
  let finish, count=0
  const series=n=>[{id:'primary',balance:[[[n,70]]],rates:[[n,3]]}]
  const result=n=>({source,provider:{data:{windows:[{id:'primary'}]},dataAt:n},charts:series(n)})
  const {bridge,events,settings,calls}=mock(name=>{
    if(name==='smoke_test')return false
    if(name==='refresh')return {providers:{}}
    if(name==='list_electron_sources')return [source]
    if(name==='codex_charts')return []
    if(name==='refresh_extra_source')return ++count===1?result(1):new Promise(resolve=>{finish=resolve})
    assert.fail(name)
  })
  await events.get('DOMContentLoaded')()
  const current=async()=> (await bridge.state()).extraCharts.example
  const initial=await current()
  assert.equal(initial[0].owner,'example')
  for(const key of ['balance','rate']){
    settings.select('example:balance')
    settings.select('example:rate')
    assert.equal((await current()).length,0)
    settings.select('example:'+key)
    assert.deepEqual(await current(),initial)
    settings.select('example:reset')
    assert.deepEqual(await current(),initial)
  }
  settings.select('example:balance')
  settings.select('example:rate')
  const refreshing=bridge.refresh()
  await tick()
  settings.select('example:rate')
  assert.deepEqual(await current(),initial)
  settings.select('example:rate')
  finish(result(2))
  await refreshing
  assert.equal((await current()).length,0)
  settings.select('example:reset')
  assert.equal((await current())[0].balance[0][0][0],2)
  assert.equal(count,2)
  assert.equal(calls.filter(([k])=>k==='refresh').length,2)
  assert.ok(!calls.some(([k])=>k==='clear_charts'))
})

test('a follower uses the latest line settings even when the poll started with both off',async()=>{
  const source={id:'example',name:'Example',revision:'r',saved:true,display:{balance:false,rate:false}}
  let finish
  const {bridge,events,settings,calls}=mock(name=>{
    if(name==='smoke_test')return false
    if(name==='list_electron_sources')return [source]
    if(name==='refresh')return new Promise(resolve=>{finish=resolve})
    if(name==='codex_charts')return []
    if(name==='supplier_charts')return {example:[{id:'primary'}]}
    assert.fail(name)
  })
  const starting=events.get('DOMContentLoaded')()
  await tick()
  settings.select('example:balance')
  finish({observer:true,providers:{},followed:[{...source,provider:{data:{windows:[]}}}]})
  await starting
  assert.equal((await bridge.state()).extraCharts.example[0].id,'primary')
  settings.select('example:reset')
  assert.equal((await bridge.state()).extraCharts.example.length,0)
  settings.select('example:rate')
  assert.equal((await bridge.state()).extraCharts.example[0].id,'primary')
  assert.equal(calls.filter(([k])=>k==='supplier_charts').length,1)
  assert.ok(!calls.some(([k])=>k==='refresh_extra_source'||k==='clear_charts'))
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
    if(name==='refresh') return {providers:{},weeklyDepth:1}
    if(name==='glm_key_status') return {supported:false}
    if(name==='list_electron_sources') return []
    if(name==='codex_charts') {
      if(args.weeklyOffset) return new Promise(resolve=>{release=resolve})
      return [{id:'week',mode:args.mode}]
    }
    assert.fail(name)
  })
  bridge.preferences({rateChart:'medium'})
  await live.events.click()
  const model=await settings.read()
  const chart=model.items.find(x=>x.id==='rateChart')
  assert.deepEqual(chart.children.find(x=>x.id==='rateMode').children.map(x=>x.id),['adaptive','off','daily','advanced'])
  settings.select('rateMode:adaptive')
  settings.adjust('deadlineMinutes',90)
  assert.equal(calls.at(-1)[1].weighted.deadlineMinutes,90)
  assert.equal(calls.at(-1)[1].weighted.halfLifeDays,3)
  bridge.stepWeek(1)
  bridge.stepWeek(-1)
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
    if (name==='codex_charts') return [{id:'week',weekOffset:args.weeklyOffset}]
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
  assert.equal(calls.at(-1)[1].week,1)
  assert.deepEqual((await bridge.state()).charts,before.charts)
  assert.equal(calls.filter(([name])=>name==='refresh').length,1)
  assert.equal(calls.filter(([name])=>name==='codex_charts').length,1)
})

test('old weekly preference is discarded and only the standalone report stays in menus',async()=>{
  const key='quota-deck-rust-display-v1'
  const storage=new Map([[key,JSON.stringify({preferences:{showLastWeek:true,balanceChart:'medium'}})]])
  const {settings,live,calls,bridge,trays}=mock((name,args)=>{
    if(name==='refresh')return {providers:{},weeklyDepth:1}
    if(name==='list_electron_sources')return []
    if(name==='codex_charts')return [{weekOffset:args.weeklyOffset}]
    if(name==='widget_menu')return
    assert.fail(name)
  },storage)
  await live.events.click()
  await bridge.contextMenu()
  const menus=[(await settings.read()).items,calls.find(([name])=>name==='widget_menu')[1].items]
  if(trays.length)menus.push(trays.at(-1).items)
  for(const items of menus){
    const codex=items.find(i=>i.id==='codex').children
    assert.ok(!codex.some(i=>i.id==='showLastWeek'))
    assert.ok(codex.some(i=>i.id==='weeklyReport'))
  }
  assert.equal((await bridge.state()).charts[0].weekOffset,0)
  bridge.stepWeek(1)
  await tick()
  assert.equal((await bridge.state()).charts[0].weekOffset,1)
  bridge.preferences({cardOpacity:77})
  assert.equal(Object.hasOwn(JSON.parse(storage.get(key)).preferences,'showLastWeek'),false)
  assert.equal(calls.filter(([name])=>name==='refresh').length,1)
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

test('edge auto-hide defaults on and a manual opt-out survives reload',async()=>{
  const windowItems=async settings=>(await settings.read()).items.find(i=>i.id==='window').children
  for(const storage of [new Map(),new Map([['quota-deck-rust-display-v1','{"edgeLength":180}']])]){
    const {settings,bridge,calls}=mock(()=>{},storage)
    const items=await windowItems(settings)
    assert.equal(items.find(i=>i.id==='edgeAutoHide').checked,true)
    assert.ok(items.some(i=>i.id==='edgeLength'))
    await bridge.onDock(()=>{})
    assert.ok(calls.some(([name,args])=>name==='dock_widget'&&args.action==='configure'&&args.enabled))
    settings.select('edgeAutoHide')
    await tick()
    const reloaded=mock(()=>{},storage)
    const after=await windowItems(reloaded.settings)
    assert.equal(after.find(i=>i.id==='edgeAutoHide').checked,false)
    assert.ok(!after.some(i=>i.id==='edgeLength'))
    await reloaded.bridge.onDock(()=>{})
    reloaded.bridge.moveStart()
    reloaded.bridge.gestureStep()
    assert.deepEqual(reloaded.calls,[['native_drag']])
  }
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

test('mini direction and power are independent, persisted and apply the same minimum to native docking and settings',async()=>{
  const {settings,bridge,calls,storage,native,trays}=mock(name=>assert.equal(name,'dock_widget'))
  const model=await settings.read()
  assert.equal(model.ranges.edgeLength.min,80)
  assert.equal((await bridge.state()).edgePower,false)
  assert.equal((await bridge.state()).edgeReverse,false)
  let power
  settings.subscribe(model=>{power=model})
  assert.equal((await bridge.state()).edgeAutoHide,true)
  settings.adjust('edgeLength',84)
  settings.select('edgeDirection:reverse')
  assert.equal((await bridge.state()).edgePower,false)
  assert.equal(calls.at(-1)[1].length,84)
  await native.get('quota-action')({payload:'edgeTheme:power'})
  settings.adjust('edgeLength',95)
  assert.equal(power.appearance.edgeLength,112)
  assert.equal(power.ranges.edgeLength.min,112)
  assert.equal(power.ranges.edgeLength.initial,112)
  assert.equal(calls.at(-1)[1].length,112)
  await tick()
  assert.ok(JSON.stringify(trays.at(-1)).includes('edgeTheme:power'))
  const restart=mock(name=>assert.equal(name,'dock_widget'),storage)
  restart.settings.subscribe(model=>{power=model})
  await restart.bridge.onDock(()=>{})
  assert.equal(restart.calls.at(-1)[1].length,112)
  assert.equal((await restart.bridge.state()).edgeReverse,true)
  restart.settings.select('edgeTheme:standard')
  assert.equal(restart.calls.at(-1)[1].length,84)
  assert.equal((await restart.bridge.state()).edgeReverse,true)
  restart.settings.adjust('edgeLength',540)
  restart.settings.select('edgeDirection:forward')
  restart.settings.select('edgeTheme:power')
  assert.equal(power.appearance.edgeLength,540)
  assert.equal((await restart.bridge.state()).edgeReverse,false)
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
  const background=read('dist/edge-power.css').match(/background: linear-gradient\(110deg,[^;]+/)[0]
  assert.equal(background.split('var(--card-alpha)').length-1,4)
  assert.match(css,/#edge-tab:hover:not\(:focus-visible\) \{ border-color: var\(--card-border-hover\)/)
  assert.match(css,/#footer \.footer-button\[hidden\] \{ display: none/)
})

test('daily hover follows the green edge above all curves without changing date boundaries',()=>{
  const context={window:{}}
  vm.runInNewContext(read('dist/chart-view.js'),context)
  const {progressTooltip,dayHoverRect}=context.window.quotaCharts
  assert.equal(progressTooltip(19.9,10.1),'时间进度 20%（落后 10%）')
  assert.equal(progressTooltip(40,65),'时间进度 40%（领先 25%）')
  assert.equal(progressTooltip(40,40),'时间进度 40%（与时间进度持平）')
  assert.equal(progressTooltip(null,15),'')
  for (const top of [15,94,97]) {
    const hit=dayHoverRect(20,90,top)
    assert.equal(hit.x,20)
    assert.equal(hit.width,70)
    assert.equal(hit.y,top-2)
    assert.equal(hit.y+hit.height,97)
  }
  assert.match(read('dist/renderer.js'),/svg\.append\(guideHit\)\s+svg\.append\(\.\.\.dailyHits\)/)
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
  const context={edgeTab,state,prefs:()=>prefs,format,window:{quotaCreditTimer(){}},el:(_,cls)=>({cls,style:{}})}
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
  state.edgePower=true
  state.edgeReverse=true
  let used
  context.window.quotaPowerMeter=(node,n)=>{assert.equal(node,meter);used=n}
  update(now)
  assert.equal(edgeTab.dataset.reverse,'true')
  assert.equal(edgeTab.dataset.power,'true')
  assert.equal(used,92)
  assert.equal(label.textContent,'周余')
  assert.equal(value.textContent,'8%')
  assert.deepEqual(marks.map(m=>m.style.left),ticks)
  state.providers={}
  update(now)
  assert.equal(used,null)
  assert.equal(value.textContent,'—')
})

test('power lamps sweep through amber, settle at solid endpoints and respect reduced motion',()=>{
  const lamps=new Map()
  const ctx={fillRect(x,y,w,h){if(y===7 && x>=5 && x<101)lamps.set(x,this.fillStyle)}}
  const meter={clientWidth:96,prepend(){}}
  let motion=false, frame
  const window={}
  vm.runInNewContext(read('dist/edge-power.js'),{
    window,document:{createElement:()=>({getContext:()=>ctx})},
    matchMedia:()=>({matches:!motion}),performance:{now:()=>0},
    requestAnimationFrame:f=>{frame=f},cancelAnimationFrame:()=>{frame=null}
  })
  const update=value=>window.quotaPowerMeter(meter,value)
  const colors=()=>[...new Set(lamps.values())]
  update(null)
  const idle=colors()[0]
  update(0)
  const green=colors()[0]
  assert.equal(colors().length,1)
  assert.notEqual(green,idle)
  motion=true
  update(100)
  frame(210)
  const [red,amber,remaining]=colors()
  assert.equal(remaining,green)
  assert.notEqual(red,amber)
  assert.equal([...lamps.values()].filter(c=>c===green).length,15)
  frame(420)
  assert.deepEqual(colors(),[red])
  motion=false
  update(25)
  assert.deepEqual(colors(),[red,amber,green])
  assert.equal([...lamps.values()].filter(c=>c===green).length,23)
  for(const value of [1,99]){
    update(value)
    assert.equal(colors()[0],red)
    assert.equal(colors().at(-1),green)
  }
  update(0)
  assert.deepEqual(colors(),[green])
})

test('coupon countdown skips used or expired entries, changes precision and releases its clock',()=>{
  const window={},body={dataset:{dock:'left'}}
  const tab={setAttribute(_,value){this.label=value},append(node){this.timer=node}}
  let job,now=0
  vm.runInNewContext(read('dist/edge-power.js'),{
    window,Date:{now:()=>now},document:{body,createElement:()=>({
      dataset:{},setAttribute(){},remove(){delete tab.timer}
    })},clearTimeout:()=>{job=null},setTimeout:(fn,delay)=>{job={fn,delay}}
  })
  const data={credits:2,creditExpiries:[0,NaN,36*HOUR,1500]}
  const update=()=>window.quotaCreditTimer(tab,data,now,'周 25%')
  update()
  assert.equal(tab.timer.textContent,'00时\n00分\n02秒')
  assert.equal(job.delay,500)
  now=500
  job.fn()
  assert.match(tab.label,/01秒到期/)
  now=1500
  job.fn()
  assert.equal(tab.timer.textContent,'1天\n11时\n59分')
  assert.equal(tab.timer.dataset.urgent,'false')
  body.dataset.dock='top'
  now=35*HOUR
  update()
  assert.equal(tab.timer.textContent,'01:00:00')
  assert.equal(tab.timer.dataset.urgent,'true')
  data.credits=0
  update()
  assert.equal(tab.timer,undefined)
  assert.equal(tab.label,'周 25%')
  assert.equal(job,null)
  data.credits=1
  update()
  tab.hidden=true
  job.fn()
  assert.equal(job,null)
})

test('Codex network drafts stay in settings; testing is read-only and save refreshes once',async()=>{
  const {settings,dialog,calls,messages,storage,events}=mock((name,args)=>{
    if(name==='smoke_test')return false
    if(name==='list_electron_sources'||name==='codex_charts')return []
    if(name==='refresh')return {providers:{}}
    if(name==='codex_network')return {mode:'auto',address:''}
    if(name==='test_codex_network')return 'login'
    if(name==='save_codex_network')return args.config
    assert.fail(name)
  })
  await events.get('DOMContentLoaded')()
  const model=await settings.read()
  const group=model.items.find(item=>item.id==='extra').children.find(item=>item.id==='provider-codex')
  assert.equal(group.children[0].label,'网络设置')
  settings.select(group.children[0].key)
  await tick()
  const click=text=>label(dialog,text).events.click()
  const address=label(dialog,'代理地址').children[0]
  const before=calls.length
  await click('手动代理')
  for(const value of ['http://proxy.example:7897','http://user@localhost:7897','http://localhost:0','http://127.0.0.1:65536','http://[::1]:8080/path']){
    address.value=value
    address.events.input()
    await click('测试连接')
    await click('保存')
  }
  address.value=' http://127.0.0.1:7897 '
  address.events.input()
  assert.equal(calls.length,before)
  await click('测试连接')
  assert.equal(dialog.open,true)
  assert.ok(label(dialog,'网络已连通，请使用 Codex CLI 登录 ChatGPT。'))
  assert.deepEqual(structuredClone(calls.slice(before)),[['test_codex_network',{config:{mode:'manual',address:'http://127.0.0.1:7897'}}]])
  await click('直连')
  assert.equal(label(dialog,'网络已连通，请使用 Codex CLI 登录 ChatGPT。'),undefined)
  await click('保存')
  await tick()
  assert.equal(dialog.open,false)
  assert.deepEqual(structuredClone(calls[before+1]),['save_codex_network',{config:{mode:'direct',address:''}}])
  assert.equal(calls.slice(before).filter(([n])=>n==='refresh').length,1)
  assert.equal(messages.filter(m=>m.type==='changed'&&m.value==='codex').length,1)
  assert.ok(!JSON.stringify([messages,[...storage]]).includes('7897'))
})

test('Codex test cannot overwrite a reopened dialog and errors never expose raw exceptions',async()=>{
  let finish
  const {settings,dialog,calls,messages}=mock(name=>{
    if(name==='codex_network')return {mode:'manual',address:'http://[::1]:8080'}
    if(name==='test_codex_network')return new Promise(resolve=>{finish=resolve})
    if(name==='save_codex_network')throw 'raw internal exception'
    assert.fail(name)
  })
  const open=async()=>{settings.select('codex:configure');await tick()}
  const click=text=>label(dialog,text).events.click()
  await open()
  assert.equal(label(dialog,'代理地址').children[0].value,'http://[::1]:8080')
  const pending=click('测试连接')
  await click('保存')
  assert.equal(calls.length,2)
  await click('取消')
  await open()
  finish('connected')
  await pending
  assert.equal(label(dialog,'连接成功，可以查询额度。'),undefined)
  await click('保存')
  assert.ok(label(dialog,'保存失败，请检查设置后重试。'))
  assert.equal(label(dialog,'raw internal exception'),undefined)
  assert.equal(dialog.open,true)
  assert.ok(!messages.some(m=>m.type==='changed'))
})

test('unreadable network settings can be repaired explicitly without auto-saving a default',async()=>{
  let finish
  const {settings,dialog,calls}=mock(name=>{
    if(name==='codex_network')throw 'unreadable'
    if(name==='save_codex_network')return new Promise(resolve=>{finish=resolve})
    assert.fail(name)
  })
  settings.select('codex:configure')
  await tick()
  assert.ok(label(dialog,'无法读取原设置，请重新选择并保存。'))
  assert.equal(calls.length,1)
  const pending=label(dialog,'保存').events.click()
  assert.deepEqual(structuredClone(calls.at(-1)),['save_codex_network',{config:{mode:'auto',address:''}}])
  await label(dialog,'取消').events.click()
  assert.equal(dialog.open,true)
  finish({mode:'auto',address:''})
  await pending
  assert.equal(dialog.open,false)
})

test('GLM and authorized custom network controls test their own drafts and save independently',async()=>{
  const source={id:'example',revision:'r1',name:'Example',saved:true}
  const {settings,dialog,calls,messages,storage,events}=mock((name,args)=>{
    if(name==='smoke_test')return false
    if(name==='list_electron_sources')return [source]
    if(name==='refresh')return {providers:{}}
    if(name==='refresh_extra_source')return {source,provider:{data:{windows:[]}}}
    if(name==='codex_charts')return []
    if(name==='provider_network')return {mode:args.id==='glm'?'auto':'direct',address:''}
    if(name==='test_provider_network'){
      if(args.id==='example'&&args.config.mode==='manual')throw '私网供应商仅支持直连'
      return 'connected'
    }
    if(name==='save_provider_network')return args.config
    assert.fail(name)
  })
  await events.get('DOMContentLoaded')()
  const model=await settings.read()
  const groups=model.items.find(item=>item.id==='extra').children
  assert.match(read('dist/settings.js'),/\['configure','network','test'\]\.includes\(item.id\)/)
  const click=text=>label(dialog,text).events.click()
  for(const [id,revision,title] of [['glm','','GLM Coding Plan'],['example','r1','Example']]){
    const group=groups.find(item=>item.id==='provider-'+id)
    const network=group.children.find(item=>item.id==='network')
    assert.equal(network.label,'网络设置')
    const before=calls.length
    settings.select(network.key)
    await tick()
    assert.ok(label(dialog,title+' · 网络设置'))
    assert.equal(!!label(dialog,'自动'),id==='glm')
    await click('手动代理')
    const address=label(dialog,'代理地址').children[0]
    address.value='http://localhost:8123'
    await click('测试连接')
    assert.ok(label(dialog,id==='glm'?'连接成功，可以查询额度。':'私网供应商仅支持直连'))
    assert.deepEqual(structuredClone(calls.slice(before)),[
      ['provider_network',{id,revision}],
      ['test_provider_network',{id,revision,config:{mode:'manual',address:address.value}}]
    ])
    await click('直连')
    await click('保存')
    await tick()
    assert.equal(dialog.open,false)
    assert.deepEqual(structuredClone(calls[before+2]),['save_provider_network',{id,revision,config:{mode:'direct',address:''}}])
    assert.equal(calls.slice(before).filter(([name])=>name==='refresh').length,1)
  }
  assert.ok(!JSON.stringify([messages,[...storage]]).includes('8123'))
})

test('unauthorized custom network stays direct when unreadable; stale tests cannot update another provider',async()=>{
  let finish
  const {events,settings,calls,dialog}=mock((name,args)=>{
    if(name==='smoke_test')return false
    if(name==='list_electron_sources')return [{id:'pending',name:'Pending',revision:'r2',saved:false}]
    if(name==='refresh')return {providers:{}}
    if(name==='codex_charts')return []
    if(name==='provider_network'){
      if(args.id==='pending')throw 'unreadable'
      return {mode:'auto',address:''}
    }
    if(name==='test_provider_network')return new Promise(resolve=>{finish=resolve})
    if(name==='save_provider_network')throw 'internal failure'
    assert.fail(name)
  })
  await events.get('DOMContentLoaded')()
  const click=text=>label(dialog,text).events.click()
  settings.select('glm:network')
  await tick()
  const testing=click('测试连接')
  await click('取消')
  settings.select('pending:network')
  await tick()
  finish('connected')
  await testing
  assert.ok(label(dialog,'请先在「配置 API 与管理」核对地址并授权，再测试连接。'))
  assert.equal(label(dialog,'连接成功，可以查询额度。'),undefined)
  assert.equal(label(dialog,'测试连接').disabled,true)
  await click('测试连接')
  assert.equal(calls.at(-1)[0],'provider_network')
  await click('保存')
  assert.deepEqual(structuredClone(calls.at(-1)),['save_provider_network',{id:'pending',revision:'r2',config:{mode:'direct',address:''}}])
  assert.ok(label(dialog,'保存失败，请检查设置后重试。'))
  assert.equal(label(dialog,'internal failure'),undefined)
})

test('weekly arrows are bounded, local and keep the most recent request on rapid clicks',async()=>{
  const pending=[]
  const {bridge,live,calls,native}=mock((name,args)=>{
    if(name==='refresh')return {providers:{},weeklyDepth:2}
    if(name==='codex_charts')return new Promise(resolve=>pending.push({resolve,offset:args.weeklyOffset}))
    return []
  })
  await live.events.click()
  bridge.stepWeek(-1)
  assert.equal((await bridge.state()).previewNextWeek,true)
  bridge.stepWeek(-1)
  assert.equal((await bridge.state()).previewNextWeek,true)
  bridge.stepWeek(1)
  assert.equal((await bridge.state()).previewNextWeek,false)
  assert.equal(pending.length,0)
  bridge.stepWeek(1)
  bridge.stepWeek(1)
  bridge.stepWeek(1)
  assert.deepEqual(pending.map(p=>p.offset),[1,2])
  pending[1].resolve([{weekOffset:2,lastWeek:true}])
  await tick()
  pending[0].resolve([{weekOffset:1,lastWeek:true}])
  await tick()
  assert.equal((await bridge.state()).charts[0].weekOffset,2)
  await native.get('quota-action')({payload:'weeklyReport'})
  assert.equal(calls.at(-1)[1].week,2)
  bridge.stepWeek(-1)
  pending[2].resolve([{weekOffset:1,lastWeek:true}])
  await tick()
  bridge.stepWeek(-1)
  await tick()
  assert.deepEqual((await bridge.state()).charts,[])
  assert.equal(Object.hasOwn((await bridge.state()).preferences,'showLastWeek'),false)
  assert.equal(calls.filter(([name])=>name==='refresh').length,1)
})

test('next week preview preserves live plots and coupon view without new requests',async()=>{
  const {bridge,live,calls}=mock(name=>{
    if(name==='refresh')return {providers:{},weeklyDepth:0}
    if(name==='codex_charts')return [{id:'week',weekOffset:0}]
    return []
  })
  bridge.preferences({balanceChart:'low'})
  bridge.weeklyView('untilExpiry')
  await live.events.click()
  const before=await bridge.state()
  bridge.stepWeek(-1)
  assert.equal((await bridge.state()).previewNextWeek,true)
  bridge.stepWeek(1)
  const after=await bridge.state()
  assert.equal(after.previewNextWeek,false)
  assert.equal(after.weeklyView,'untilExpiry')
  assert.deepEqual(after.charts,before.charts)
  assert.equal(calls.filter(([name])=>name==='refresh').length,1)
  assert.equal(calls.filter(([name])=>name==='codex_charts').length,1)
})

test('a failed week request restores the displayed cursor without swallowing history warnings',async()=>{
  const offsets=[]
  let fail=true
  const {bridge,live}=mock((name,args)=>{
    if(name==='refresh')return {providers:{},weeklyDepth:2,historyNotice:'只读跟随'}
    if(name==='codex_charts'){
      offsets.push(args.weeklyOffset)
      if(fail && args.weeklyOffset)throw Error('calculation failed')
      return [{id:'5h',weekOffset:null},{id:'week',weekOffset:args.weeklyOffset}]
    }
    return []
  })
  bridge.preferences({balanceChart:'low'})
  await live.events.click()
  bridge.stepWeek(1)
  await tick()
  assert.equal((await bridge.state()).chartNotice,'图表计算失败')
  bridge.stepWeek(-1)
  assert.deepEqual(offsets,[0,1])
  assert.equal((await bridge.state()).previewNextWeek,true)
  assert.equal((await bridge.state()).chartNotice,null)
  bridge.stepWeek(1)
  fail=false
  bridge.stepWeek(1)
  await tick()
  fail=true
  bridge.stepWeek(1)
  await tick()
  assert.equal((await bridge.state()).charts[1].weekOffset,1)
  bridge.stepWeek(-1)
  await tick()
  assert.deepEqual(offsets,[0,1,1,2,0])
  assert.equal((await bridge.state()).chartNotice,null)
  assert.equal((await bridge.state()).historyNotice,'只读跟随')
})

test('native drag only re-arms after a rejection, for one more held step in the same gesture',async()=>{
  for(const docked of [true,false]) {
    let attempts=0
    const fail=()=>{attempts++;throw Error('native refused move')}
    const storage=new Map([['quota-deck-rust-display-v1',JSON.stringify({edgeAutoHide:docked})]])
    const {bridge}=mock((name,args)=>{
      assert.equal(name,'dock_widget')
      assert.equal(args.action,'drag')
      return fail()
    },storage,fail)
    bridge.moveStart()
    bridge.gestureStep()
    bridge.gestureStep()
    assert.equal(attempts,1)
    await tick()
    assert.equal(attempts,1)
    bridge.gestureStep()
    await tick()
    bridge.gestureStep()
    assert.equal(attempts,2)
    bridge.gestureEnd()
    bridge.gestureStep()
    assert.equal(attempts,2)
  }
})

test('late drag failures cannot revive ended, resized, locked or newer gestures',async()=>{
  for(const action of ['end','resize','lock','new']) {
    let attempts=0,reject
    const {bridge}=mock(()=>{
      if(++attempts===1)return new Promise((_,r)=>{reject=r})
    })
    bridge.moveStart()
    bridge.gestureStep()
    if(action==='end')bridge.gestureEnd()
    if(action==='resize')bridge.resizeStart('e')
    if(action==='lock'){bridge.lock(true);bridge.lock(false)}
    if(action==='new'){bridge.moveStart();bridge.gestureStep()}
    reject(Error('late rejection'))
    await tick()
    bridge.gestureStep()
    assert.equal(attempts,action==='new'?2:1)
  }
})

test('capture refusal and a new primary mouse id cannot wedge native window movement',()=>{
  const source=read('dist/renderer.js')
  const handlers=new Map(),surfaceHandlers=new Map()
  let moves=0,ends=0,steps=0,grabs=0
  const window={
    addEventListener:(k,f)=>handlers.set(k,f),
    quotaDeck:{moveStart(){moves++},gestureEnd(){ends++},gestureStep(){steps++}}
  }
  const surface={
    addEventListener:(k,f)=>surfaceHandlers.set(k,f),
    setPointerCapture(){grabs++;throw Object.assign(Error('inactive pointer'),{name:'NotFoundError'})},
    hasPointerCapture(){return false}
  }
  const document={body:{classList:{add(){},remove(){}}}}
  const functions=source.slice(source.indexOf('function beginWindowGesture('),source.indexOf("document.querySelector('#settings').addEventListener"))
  const listeners=source.slice(source.indexOf("window.addEventListener('blur', () => {",source.indexOf('function endWindowGesture()')),
    source.indexOf("edgeTab.addEventListener('click'",source.indexOf('function endWindowGesture()')))
  const suppressed=vm.runInNewContext(`let windowGesture=null, suppressTitleClick=false,state={locked:false}
    ${source.match(/const MOVE_THRESHOLD = [0-9]+/)[0]}
    ${functions}
    ${listeners}
    ;()=>suppressTitleClick`,{window,document,surface,finishReorder(){}})
  const press=(pointerId,pointerType='mouse',title=false)=>{
    const target={closest:selector=>title && selector==='.card-head'?surface:null}
    const event={isPrimary:true,button:0,pointerId,pointerType,target,clientX:0,clientY:0,preventDefault(){}}
    handlers.get('pointerdown')(event)
    surfaceHandlers.get('pointerdown')(event)
  }
  press(1)
  handlers.get('pointermove')({pointerId:1,buttons:1})
  assert.equal(steps,1)
  press(2,'pen')
  assert.equal(moves,1)
  assert.equal(ends,0)
  press(3)
  assert.equal(grabs,2)
  assert.equal(moves,2)
  assert.equal(ends,1)
  handlers.get('pointermove')({pointerId:3,buttons:0})
  assert.equal(ends,2)
  assert.equal(steps,1)
  press(4,'mouse',true)
  handlers.get('pointermove')({pointerId:4,buttons:1,clientX:4,clientY:0})
  handlers.get('pointerup')({pointerId:4})
  assert.equal(suppressed(),false)
  assert.equal(steps,1)
  press(5,'mouse',true)
  handlers.get('pointermove')({pointerId:5,buttons:1,clientX:5,clientY:0})
  assert.equal(suppressed(),true)
  assert.equal(steps,2)
  handlers.get('blur')()
  handlers.get('pointermove')({pointerId:5,buttons:1})
  assert.equal(steps,2)
  assert.equal(ends,4)
})

test('accepted native drag never repeats, even after its promise resolves',async()=>{
  for(const docked of [true,false]) {
    const storage=new Map([['quota-deck-rust-display-v1',JSON.stringify({edgeAutoHide:docked})]])
    const {bridge,calls}=mock(()=>{},storage)
    bridge.moveStart()
    bridge.gestureStep()
    await tick()
    bridge.gestureStep()
    assert.equal(calls.length,1)
    assert.equal(calls[0][0],docked?'dock_widget':'native_drag')
  }
})
