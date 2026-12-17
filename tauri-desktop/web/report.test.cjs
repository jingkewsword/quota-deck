const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const vm = require('node:vm')
const {test} = require('node:test')

const source = fs.readFileSync(path.join(__dirname, 'report.js'), 'utf8')
const start = Date.UTC(2026, 10, 1)
const hour = 3_600_000
const section = {
  title:'每周', range:'11-01 至 12-01', start, end:start+hour*24*30,
  days:[{date:'11-01', used:0, rate:0}, {date:'11-02', used:null, rate:null}, {date:'11-03',used:120,rate:6}]
    .map((day,i)=>({...day,start:start+i*hour*24,end:start+(i+1)*hour*24})),
  cycles:[
    {start,end:start,used:80,windowStart:start-hour,windowEnd:start+hour/2,endKind:'early'},
    {start:start+hour,end:start+hour*2,used:70,windowStart:start+hour/2,windowEnd:start+hour*168.5,endKind:'expected'}
  ],
  balance:[[[start,100],[start+hour,90]],[[start+hour*4,75],[start+hour*5,65]]],
  rate:[[[start,0],[start+hour,10]],[[start+hour*5,6]]]
}

function api() {
  const texts=[], strokes=[], points=[]
  const ctx = new Proxy({
    fillText:(text,x,y)=>texts.push({text,x,y}),
    stroke:()=>strokes.push(true), arc:()=>points.push(true)
  }, {get:(o,k)=>o[k]??(()=>{})})
  const canvas = {
    getContext:()=>ctx,
    toBlob:cb=>cb(new Blob(['png']))
  }
  const scope = {document:{createElement:()=>canvas}, TextEncoder}
  vm.runInNewContext(source.replace(/startReport\(\)\s*$/, ''),scope)
  return {...scope,canvas,texts,strokes,points}
}

test('lists observed periods and distinguishes zero from a gap',()=>{
  const {formatSection}=api()
  const view=formatSection(section,false)
  assert.equal(view.total,'120.00%')
  assert.equal(view.rows[0].used,'0.00%')
  assert.equal(view.rows[1].used,'无记录')
  assert.equal(view.rows[1].fraction,null)
  assert.equal(view.rows[2].fraction,1)
  assert.equal(view.events.length,2)
  assert.match(view.events[0].note,/提前结束 · 1小时30分/)
  assert.match(view.events[1].label,/已用 70.00%/)
  assert.match(view.events[1].date,/预计/)
  const cycles=formatSection(section,true)
  assert.equal(cycles.rows[0].detail,cycles.rows[0].name)
  assert.equal(cycles.rows[0].used,'80.00%')
  assert.equal(cycles.rows[0].fraction,.8)
  assert.equal(cycles.rows[1].used,'70.00%')
  assert.equal(cycles.total,null)
  assert.equal(cycles.average,'—')
})

test('the header and exports use the per-window average, independent of daily totals',async()=>{
  const {formatSection,png,csv,texts}=api()
  const sample={...section,averageCycleUsage:75,cycles:section.cycles.map(c=>({...c,complete:true}))}
  const view=formatSection(sample,false)
  assert.equal(view.average,'75.00%')
  assert.equal(view.total,'120.00%')
  assert.equal(view.events.length,2)
  assert.equal(formatSection({...sample,averageCycleUsage:0},true).average,'0.00%')
  const selected={summary:true,balance:false,rate:false}
  await png([view],selected,'上周','')
  assert.ok(texts.some(v=>v.text==='每周期平均 75.00%'))
  const output=new TextDecoder().decode(csv([view],selected))
  assert.match(output,/"每周期平均".*,75,.*"仅计完整周期"/)
  assert.match(output,/"周期累计".*,80,/)
})

test('cycle PNG and CSV keep the last counter without summing across boundaries',async()=>{
  const {formatSection,png,csv,texts}=api()
  const report=[formatSection(section,true)]
  const selected={summary:true,balance:false,rate:false}
  await png(report,selected,'按周期','')
  assert.ok(texts.some(v=>v.text==='70.00%'))
  assert.ok(!texts.some(v=>v.text.includes('150.00%')))
  const rows=new TextDecoder().decode(csv(report,selected)).trim().split('\r\n')
  assert.match(rows[1],/"额度周期".*提前结束/)
  assert.match(rows[2],/"周期累计".*,80,.*"截至末次采样，未计入均值"/)
  assert.match(rows[4],/"预计重置"/)
  assert.match(rows[5],/"周期累计".*,70,.*"截至末次采样，未计入均值"/)
  assert.ok(texts.some(v=>v.text.includes('提前结束')))
  assert.ok(texts.some(v=>v.text.includes('预计')))
})

test('uncertain boundaries stay intervals in the cycle view and exported records',()=>{
  const {formatSection,csv}=api()
  const report=formatSection({...section,cycles:[{...section.cycles[0],endKind:'uncertain'}]},true)
  assert.match(report.rows[0].note,/之间/)
  const rows=new TextDecoder().decode(csv([report],{summary:true})).split('\r\n')
  assert.match(rows[1],/"额度周期","[^"]+",,/)
  assert.match(rows[2],/"结束区间","[^"]+","[^"]+"/)
})

test('PNG honors the chosen layers and preserves gaps and isolated samples',async()=>{
  const {formatSection,png,strokes,points,texts} = api()
  await png([formatSection(section,true)],{summary:false,balance:true,rate:true},'按周期','')
  assert.equal(strokes.length,3)
  assert.equal(points.length,1)
  assert.ok(texts.some(v=>v.text==='余额'))
  assert.ok(texts.some(v=>v.text==='消耗速率'))
  assert.ok(!texts.some(v=>v.text==='周期已用'))
})

test('full-length PNG includes events and the last rows outside the visible area',async()=>{
  const {formatSection,png,canvas,texts,strokes}=api()
  const cycles = Array.from({length:269},(_,i)=>({start:start+i*hour*5,end:start+(i+1)*hour*5,used:i===268?99:20,windowStart:start+i*hour*5,windowEnd:start+(i+1)*hour*5,endKind:'scheduled'}))
  await png([formatSection({...section,cycles},true)],{summary:true,balance:false,rate:false},'按周期','')
  assert.equal(strokes.length,0)
  assert.ok(texts.some(v=>v.text==='99.00%'))
  assert.ok(texts.some(v=>v.text==='周期明细'))
  assert.ok(canvas.height<=16000)
  assert.ok(texts.at(-1).y<canvas.height)
})

test('CSV keeps runs separate, skips unselected layers and neutralizes formula cells',()=>{
  const {csv,formatSection}=api()
  const data = [formatSection({...section,title:'\t=1+1,"x"'},false)]
  const bytes=csv(data,{rate:true})
  assert.deepEqual([...bytes.subarray(0,3)],[239,187,191])
  const [heading,...rows]=new TextDecoder().decode(bytes).trim().split('\r\n')
  assert.equal(heading,'窗口,记录,起始时间,结束时间,用量(%),每小时均耗(%),余额(%),消耗速率(%/h),分段,备注')
  assert.equal(rows.length,3)
  assert.ok(rows.every(line=>line.startsWith('"\' =1+1,""x"""') && line.includes('消耗速率')))
  assert.match(rows[2],/,6,2,""$/)
  assert.match(rows[2],/2026-\d\d-\d\d \d\d:\d\d:\d\d[+-]\d\d:\d\d/)
  assert.throws(()=>csv([], {summary:true}),/暂无记录/)
})

test('account expiry clears report and cancels a delayed response or pending export', async()=>{
  const controls = {}
  function control(id) {
    return controls[id] ??= {
      addEventListener(name,cb){this[name]=cb},
      querySelectorAll(){return [{checked:true,value:'summary',addEventListener(){}}]},
      replaceChildren(){this.textContent=''},
      close(){this.open=false},
      showModal(){this.open=true}
    }
  }
  let reply
  const saved = []
  const window = {
    reportPreferences:{week:1},scrollTo(){},
    __TAURI__:{core:{invoke:(cmd,bytes,opts)=>{
      if (cmd==='weekly_report_data') return new Promise(resolve=>{reply=resolve})
      saved.push([cmd,opts.headers['x-qd-report-revision']])
      throw '用量历史已失效，请重新打开。'
    }}}
  }
  const scope = {window,document:{
    documentElement:{classList:{toggle(){}}}, querySelector:control, querySelectorAll:()=>[]
  },ResizeObserver:class{disconnect(){}},TextEncoder}
  vm.runInNewContext(source.replace(/startReport\(\)\s*$/, 'append=()=>{};render=()=>{};startReport()'),scope)
  window.expireReport()
  reply({revision:'1',sections:[section]})
  await new Promise(resolve=>setImmediate(resolve))
  assert.equal(control('#export').disabled,true)
  const load=window.loadReport({week:1})
  reply({revision:'2',sections:[section]})
  await load
  assert.equal(control('#export').disabled,false)
  control('#export').click()
  assert.equal(control('dialog').open,true)
  window.expireReport()
  assert.equal(control('dialog').open,false)
  await control('#csv').click()
  assert.equal(saved.length,0)
  const next=window.loadReport({week:1})
  reply({revision:'4',sections:[section]})
  await next
  await control('#csv').click()
  assert.deepEqual(saved,[['save_weekly_csv','4']])
  assert.equal(control('#export').disabled,true)
  assert.match(control('output').textContent,/已失效/)
})
