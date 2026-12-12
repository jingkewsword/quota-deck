'use strict'
const {test} = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs/promises')
const path = require('node:path')
const os = require('node:os')
const {encode, decode, codexHistory} = require('../desktop/collector.cjs')

test('memory frames carry only fresh numbers and require identical visible configuration', () => {
  const source = {id:'example',name:'Example',slots:[{id:'week',label:'Week'}],request:{url:'private'}}
  const providers = {
    codex:{data:{id:'private'}},
    glm:{dataAt:99,data:{level:'pro',tokenWindow:{usedPercent:32},secret:'private'}},
    example:{dataAt:98,data:{windows:[{id:'week',label:'private',usedPercent:12}],planType:'private'}}
  }
  const frame = encode(providers,[source],10,100)
  assert.ok(!JSON.stringify(frame).includes('private'))
  const copy = decode(frame,[source],100)
  assert.equal(copy.minutes,10)
  assert.equal(copy.providers.example.data.windows[0].label,'Week')
  assert.equal(copy.providers.glm.dataAt,99)
  assert.equal(decode(frame,[{...source,request:{url:'new'}}],100).providers.example.data,null)
  assert.equal(decode(frame,[{...source,visible:false}],100).providers.example,undefined)
  assert.equal(decode(frame,[source],10_000_000).providers.glm.data,null)
  assert.equal(decode(frame,[source],1).providers.example.data,null)
  assert.equal(decode(null,[source]).providers.example.data,null)
})

test('follower never creates a scope or shows a switched member or raw history fields',async t=>{
  const dir=await fs.mkdtemp(path.join(os.tmpdir(),'qd-collector-'))
  const file=path.join(dir,'history.jsonl')
  t.after(async()=>{await fs.unlink(file);await fs.rmdir(dir)})
  const now=1_800_000_000_000
  const row={timestampMs:now,provider:'codex',historyScope:'mine',data:{planType:'plus',account:'private',credits:1,
    windows:[{id:'primary_window',usedPercent:40,periodMs:18_000_000,resetAt:now+1000}]}}
  await fs.writeFile(file,[row,{...row,historyScope:'other',timestampMs:now+1}].map(r=>JSON.stringify(r)).join('\n'))
  const store={forExistingAccount:async()=> 'mine'}
  const identity=async()=>({workspaceId:'a',userId:'b'})
  const result=await codexHistory(file,identity,store,now+1)
  assert.equal(result.provider.dataAt,now)
  assert.equal(result.samples.length,1)
  assert.equal(result.provider.data.credits,1)
  assert.ok(!JSON.stringify(result).includes('private'))
  let reads=0
  const changed=await codexHistory(file,async()=>({workspaceId:'a',userId:String(++reads)}),store,now+1)
  assert.equal(changed.provider.data,null)
  assert.equal((await codexHistory(file,identity,{},now+1)).samples.length,0)
})
