'use strict'
const test=require('node:test')
const assert=require('node:assert/strict')
const fs=require('node:fs')
const path=require('node:path')
const vm=require('node:vm')
const code=fs.readFileSync(path.join(__dirname,'updater.js'),'utf8')
const tick=()=>new Promise(resolve=>setImmediate(resolve))

// Synthetic native state only: no network, profile or real installer.
async function view(initial,widget=false) {
  const nodes=new Map(), calls=[]
  let receive, click, snapshot=initial
  function element(id) {
    if(!nodes.has(id))nodes.set(id,{
      id, closest(){return this},
      setAttribute(k,v){this[k]=v},removeAttribute(k){delete this[k]},
      classList:{toggle(k,v){this[k]=v}}
    })
    return nodes.get(id)
  }
  const native={
    window:{getCurrentWindow:()=>({listen:async(name,fn)=>{
      assert.equal(name,'updater-state')
      receive=fn
    }})},
    core:{invoke:async(name,args)=>{
      calls.push([name,args])
      return snapshot
    }}
  }
  const document={
    getElementById:id=>!widget && id==='settings'?null:element(id),
    querySelector:()=>element('tab'),
    addEventListener:(_,fn)=>{click=fn}
  }
  vm.runInNewContext(code,{window:{__TAURI__:native},document})
  await tick()
  const ui=id=>element('update-'+id)
  return {
    calls,ui,version:element('version'),badge:element(widget?'settings':'tab').classList,
    press:id=>click({target:ui(id)}),
    emit:value=>receive({payload:snapshot={...snapshot,...value}})
  }
}
const available={revision:2,phase:'available',version:'1.0.2',notes:'<img src=x>',date:'2026-12-10T00:00:00Z',autoCheck:true}
test('background state only badges the gear and About; skips are per version',async()=>{
  for(const widget of [true,false]){
    const {calls,badge,emit,ui}=await view(available,widget)
    assert.equal(badge['update-dot'],true)
    if(!widget){
      assert.equal(ui('notes').textContent,'<img src=x>')
      assert.match(ui('status').textContent,/1\.0\.2 · 2026-12-10/)
    }
    emit({revision:3,skippedVersion:'1.0.2'})
    assert.equal(badge['update-dot'],false)
    emit({revision:4,version:'1.0.3'})
    assert.equal(badge['update-dot'],true)
    assert.deepEqual(calls,[['updater_state',undefined]])
  }
})
test('manual check and retry ignore auto and skip; release target is native',async()=>{
  const {calls,press,emit,ui}=await view({...available,autoCheck:false,skippedVersion:'1.0.2'})
  assert.equal(ui('skip').hidden,true)
  await press('check')
  emit({revision:3,phase:'error',error:'无法连接'})
  assert.equal(ui('check').textContent,'重试')
  assert.equal(ui('install').hidden,true)
  await press('release')
  await press('check')
  emit({revision:4,phase:'current',error:null})
  assert.equal(ui('status').textContent,'已是最新版本')
  await press('auto')
  assert.equal(calls.at(-1)[1].enabled,true)
  assert.deepEqual(calls.slice(1,4),[['updater_check',undefined],['updater_open_release',undefined],['updater_check',undefined]])
})
test('version-bound explicit install, stale event rejection and download-only cancellation',async()=>{
  const {calls,press,emit,ui}=await view(available)
  const first=press('install')
  await press('install')
  await first
  assert.equal(calls.length,2)
  assert.equal(calls[1][0],'updater_install')
  assert.equal(calls[1][1].version,'1.0.2')
  emit({revision:3,phase:'downloading',downloaded:1024,total:4096})
  assert.match(ui('size').textContent,/1.0 KB .*25%/)
  emit({revision:4,total:null})
  assert.equal(ui('progress').value,undefined)
  await press('cancel')
  assert.equal(calls.at(-1)[0],'updater_cancel')
  emit({revision:6,phase:'installing'})
  emit({revision:5,phase:'downloading'})
  await press('cancel')
  await press('install')
  assert.equal(calls.length,3)
  assert.equal(ui('check').disabled,true)
})

test('portable About distinguishes the EXE and keeps installation opt-in',async()=>{
  const {version,ui,calls,emit}=await view({...available,portable:true,currentVersion:'1.0.1'})
  assert.equal(version.textContent,'版本 1.0.1 · 免安装版')
  assert.equal(calls.length,1)
  emit({revision:3,phase:'installing'})
  assert.match(ui('status').textContent,/替换程序/)
})
