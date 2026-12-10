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
function mock(response) {
  const calls=[],storage=new Map(),timers=new Map(),native=new Map()
  const element=()=>({children:[],events:{},dataset:{},append(...a){this.children.push(...a)},prepend(x){this.children.unshift(x)},
    setAttribute(){},addEventListener(name,cb){this.events[name]=cb}})
  const footer=element(),surface=element()
  const document={body:element(),createElement:element,querySelector:()=>footer,getElementById:()=>surface}
  const fakeWindow={addEventListener(){},__TAURI__:{core:{async invoke(name,args){calls.push([name,args]);return response()}},
    window:{getCurrentWindow:()=>({setAlwaysOnTop:async()=>{},listen:async(name,cb)=>{native.set(name,cb)}})}}}
  const globals={window:fakeWindow,document,structuredClone,matchMedia:()=>({matches:true,addEventListener(){}}),
    localStorage:{getItem:k=>storage.get(k),setItem:(k,v)=>storage.set(k,v)},setTimeout:(f,t)=>{timers.set(f,t);return f},
    clearTimeout:f=>timers.delete(f),console}
  Object.assign(fakeWindow,globals)
  const context=vm.createContext(fakeWindow)
  for (const file of ['dist/quota-format.js','dist/upstream.js','web/bridge.js']) vm.runInContext(read(file),context)
  return { bridge:fakeWindow.quotaDeck,live:footer.children[0],calls,storage,timers,native }
}
test('demo starts with both original cards and never invokes a network command',async()=>{
  const {bridge,calls}=mock(()=>assert.fail('network'))
  const s=await bridge.state()
  assert.equal(s.demo,true)
  assert.deepEqual(Object.keys(s.providers).sort(),['codex','glm'])
  await bridge.refresh()
  assert.equal(calls.length,0)
  bridge.preferences({theme:'light',collapse:{codex:true},visible:[]})
  assert.equal((await bridge.state()).resolvedTheme,'light')
  assert.deepEqual((await bridge.state()).preferences.visible,['glm','codex'])
})
test('live requires opt-in and stale charts clear after failed refresh',async()=>{
  let fails=false
  const n=Date.now(),w={id:'primary_window',resetAt:n+HOUR*3,periodMs:HOUR*5,usedPercent:40}
  const rows=[1,2].map(i=>({provider:'codex',timestampMs:n-i*60000,sampleIntervalMs:300000,data:{windows:[{...w,usedPercent:40-i}]}})).reverse()
  const {bridge,live,calls,storage,timers}=mock(()=>{
    if(fails)throw Error('offline')
    return structuredClone({providers:{codex:{data:{windows:[w],creditExpiries:['2030-01-01T00:00:00Z','invalid']}}},history:rows})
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
  assert.equal((await bridge.state()).demo,true)
  assert.equal(timers.size,0)
})

test('Windows tray refresh reuses widget refresh without opting demo into live data',async()=>{
  const {bridge,live,calls,native}=mock(()=>({providers:{},history:[]}))
  const refresh=native.get('quota-tray-refresh')
  assert.ok(refresh)
  await refresh()
  assert.equal(calls.length,0)
  await live.events.click()
  await refresh()
  assert.equal((await bridge.state()).demo,false)
  assert.deepEqual(calls.map(c=>c[0]),['refresh','refresh'])
})
