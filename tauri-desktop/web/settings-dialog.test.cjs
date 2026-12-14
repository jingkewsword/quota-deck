'use strict'

const test=require('node:test')
const assert=require('node:assert/strict')
const vm=require('node:vm')
const fs=require('node:fs')
const path=require('node:path')

// Standalone settings WebView: no native credentials or network calls.
function fixture(supported=true) {
  let channel
  const calls=[]
  const element=tag=>({
    tag,dataset:{},children:[],events:{},
    append(...nodes){this.children.push(...nodes)},
    prepend(node){this.children.unshift(node)},
    replaceChildren(){this.children=[]},
    querySelectorAll(type){return flatten(this).filter(n=>n.tag===type)},
    getBoundingClientRect(){return {left:10,top:20,right:410,bottom:500}},
    setAttribute(){},addEventListener(type,fn){this.events[type]=fn},
    showModal(){this.open=true},close(){this.open=false}
  })
  const flatten=node=>[node,...node.children.flatMap(flatten)]
  const document={body:element('body'),createElement:element,querySelector:element}
  const invoke=async(name,args)=>{
    calls.push(name)
    if(name==='list_electron_sources')return [{id:'test',name:'Example',revision:'one'}]
    if(name==='source_draft')return {}
    if(name==='glm_key_status')return {supported}
    if(name==='clear_glm_key')return
    throw Error(name)
  }
  vm.runInNewContext(fs.readFileSync(path.join(__dirname,'settings-bridge.js'),'utf8'),{
    window:{addEventListener(){},__TAURI__:{core:{invoke},window:{getCurrentWindow:()=>({})}}},
    document,BroadcastChannel:class { constructor(){channel=this} postMessage(){} }
  })
  const panel=document.body.children[0]
  const open=async id=>{
    channel.onmessage({data:{type:'dialog',value:id}})
    await new Promise(resolve=>setImmediate(resolve))
  }
  const find=text=>flatten(panel).find(n=>n.textContent===text)
  const pointer=(type,x,overrides={})=>{
    let stopped=false
    panel.events[type]({target:panel,isPrimary:true,button:0,pointerId:1,clientX:x,clientY:30,
      preventDefault(){},stopPropagation(){stopped=true},...overrides})
    return stopped
  }
  return {panel,open,find,pointer,calls}
}

test('only a complete primary backdrop click dismisses the source editor',async()=>{
  const {panel,open,pointer,calls,find}=fixture()
  await open('@new')
  assert.equal(find('保存并核对').className,'action dialog-save')
  pointer('pointerdown',11)
  pointer('click',11)
  pointer('pointerdown',11)
  pointer('click',5)
  pointer('pointerdown',5)
  pointer('click',11)
  pointer('pointerdown',5,{button:2})
  pointer('click',5)
  pointer('pointerdown',5)
  pointer('pointercancel',5)
  pointer('click',5)
  pointer('pointerdown',5)
  pointer('click',5,{pointerId:2})
  assert.equal(panel.open,true)
  pointer('pointerdown',5)
  assert.equal(pointer('click',5),true)
  assert.equal(panel.open,false)
  assert.deepEqual(calls,[])
})

test('edit can dismiss without saving but delete confirmation is not light-dismissable',async()=>{
  const {panel,open,pointer,calls,find}=fixture()
  await open('test')
  await find('编辑配置').events.click()
  assert.equal(find('保存配置').className,'action dialog-save')
  pointer('pointerdown',5)
  pointer('click',5)
  assert.equal(panel.open,false)
  await open('test')
  await find('删除供应商').events.click()
  pointer('pointerdown',5)
  pointer('click',5)
  assert.equal(panel.open,true)
  assert.equal(find('确认删除并忘记 Key').className,'action')
  assert.deepEqual(calls,['list_electron_sources','source_draft','list_electron_sources'])
})

test('GLM clear remains separate from the cancel/save pair and follows native support',async()=>{
  for(const enabled of [false,true]){
    const {panel,open,find,calls}=fixture(enabled)
    await open('glm')
    const [clear,pair]=panel.children.at(-1).children
    assert.equal(clear,find('清除本机 GLM Key'))
    assert.equal(clear.className,'action dialog-clear')
    assert.deepEqual(pair.children.map(n=>n.textContent),['取消','保存 GLM Key'])
    assert.equal(pair.children[1].disabled,!enabled)
    assert.equal(clear.disabled,!enabled)
    await clear.events.click()
    assert.equal(calls.includes('clear_glm_key'),enabled)
    assert.equal(panel.open,!enabled)
  }
})
