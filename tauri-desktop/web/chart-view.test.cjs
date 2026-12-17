const test = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs'), path = require('node:path'), vm = require('node:vm')
const window = { QuotaFormat:require('../../desktop/quota-format.js') }
vm.runInNewContext(fs.readFileSync(path.join(__dirname,'chart-view.js'),'utf8'), {window})
const charts = window.quotaCharts, hour = 3600000, week = 168*hour

test('balance markers distinguish observations, scheduled dates and gaps without claiming coupon use',()=>{
  const t = new Date(2026,11,15,0,3).getTime()
  const markers = []
  function render(event) {
    charts.balanceEvents({append:m=>markers.push(m)}, {start:t-hour,end:t,
      resets:[{fromTime:t-300000,t,from:73,to:100,...event}]}, ()=>1000, v=>100-v,
      ()=>({style:{},dataset:{},classList:new Set(),
        setAttribute(k,v){this[k]=v}}))
    return markers.at(-1)
  }
  const full = render({kind:'restored'})
  assert.match(full.dataset.tooltip,/12-15 00:03 观测到提前恢复满额\n73% → 100%（\+27 个百分点）/)
  assert.equal(full.style.height,'27%')
  assert.equal(full['aria-label'],full.dataset.tooltip)
  const reset = render({kind:'scheduled',due:t-240000,from:90,to:85})
  assert.match(reset.dataset.tooltip,/周期重置\n90% → 85%\n原定重置时间 12-14 23:59/)
  assert.equal(reset.style.height,'0%')
  const gap = render({kind:'rise',gap:true})
  assert.match(gap.dataset.tooltip,/12-14 23:58 至 12-15 00:03 期间缺测\n额度回升/)
  assert.equal(gap.style.height,'0%')
  assert.ok(gap.classList.has('event-gap'))
  assert.ok(render({kind:'rise',to:74}).classList.has('event-small'))
  assert.match(render({kind:'earlyCycle'}).dataset.tooltip,/提前进入新周期/)
  assert.match(render({kind:'newCycle',gap:true}).dataset.tooltip,/缺测\n进入新周期/)
  render({kind:'rise',t:t+1})
  assert.equal(markers.length,6)
  for(const m of markers) assert.doesNotMatch(m.dataset.tooltip,/用券|重置券/)
})

test('rate gaps have separate vertical markers and isolated readings stay dots',()=>{
  const a=[[0,1],[hour,4]], single=[[hour+60000,11]], b=[[2*hour,3],[3*hour,0]]
  const runs=[a,single,b], before=structuredClone(runs)
  const x=t=>t/hour, y=v=>10-v
  assert.equal(charts.rateGapEdges(runs,x,y),'M1 6 V10 M2 7 V10')
  const first=[[0,4]], last=[[4*hour,9]]
  assert.equal(charts.rateGapEdges([first,last],x,y),'')
  assert.equal(charts.rateGapEdges([a],x,y),'')
  assert.equal(charts.rateGapEdges([first,b,last],x,y),'M2 7 V10 M3 10 V10')
  assert.deepEqual(runs,before)
})

test('weekly header is conditional, and consumed or expired coupons never shorten the next cycle',()=>{
  const win={periodMs:week,resetAt:week}, options={codex:true,credits:2,creditExpiries:[week,14*hour,10*hour]}
  assert.equal(charts.credit(win,options,6*hour),10*hour)
  assert.equal(charts.credit(win,options,10*hour),14*hour)
  assert.equal(charts.credit(win,options,14*hour),null)
  assert.equal(charts.credit(win,{...options,credits:0},6*hour),null)
  assert.equal(charts.credit({periodMs:5*hour,resetAt:11*hour},options,7*hour),null)
  assert.equal(charts.credit(win,{...options,codex:false},6*hour),null)
})
test('coupon view clips forecasts to the same endpoint without changing the underlying samples',()=>{
  const plot={start:0,end:week,projection:{start:6*hour,end:16*hour,remaining:0,depleted:true},
    forecastRate:3,balance:[[[6*hour,30]]],rate:[[[6*hour,4]]],guide:[[6*hour,4],[14*hour,2]],
    budget:{remaining:30},daily:[{used:70}]}
  const original=structuredClone(plot)
  const view=charts.until(plot,10*hour)
  assert.equal(view.start,0)
  assert.equal(view.end,10*hour)
  assert.deepEqual(structuredClone(view.guide.at(-1)),[10*hour,3])
  assert.equal(view.projection.remaining,18)
  assert.equal(view.projection.depleted,false)
  assert.equal(view.budget,null)
  assert.equal(view.rate,plot.rate)
  assert.deepEqual(plot,original)
  const target=charts.until({...plot,creditTarget:10*hour},10*hour)
  assert.equal(target.budget.remaining,30)
  const earlier={...plot,budget:{remaining:30,depletionAt:14*hour}}
  assert.equal(charts.until(earlier,15*hour).budget.depletionAt,14*hour)
  assert.equal(charts.until(earlier,10*hour).budget,null)
  assert.equal(charts.until(plot,17*hour).projection.depleted,true)
})
test('coupon caption keeps the gold depletion time, separate from the green projection',()=>{
  const title={children:[],append(el){this.children.push(el.textContent)}}
  const browser={QuotaFormat:window.QuotaFormat}
  const document={createElement:()=>({})}
  vm.runInNewContext(fs.readFileSync(path.join(__dirname,'chart-view.js'),'utf8'),{window:browser,document})
  const depletionAt=new Date(2026,11,16,23,0).getTime()
  const render=budget=>{
    title.children=[]
    browser.quotaCharts.pace({firstElementChild:title},
      {budget,rate:[[[hour,3]]],projection:{end:depletionAt-hour}},hour,60000)
    assert.equal(title.textContent,'实测 3.0')
    return title.children
  }
  assert.deepEqual(render({meanPerHour:2,depletionAt}),['预测均速 2.0','预计 12-16 23:00 耗尽'])
  assert.deepEqual(render({meanPerHour:2}),['目标均速 2.0'])
  assert.deepEqual(render(null),[])
})
test('the rate scale is stable for minor changes and separate between views',()=>{
  const plot={id:'weekly',start:0,end:week}
  assert.equal(charts.axis(plot,17),20)
  assert.equal(charts.axis(plot,14),20)
  assert.equal(charts.axis({...plot,end:12*hour},14),15)
  assert.equal(charts.axis(plot,5),5)
  const hours=charts.ticks(6*hour,5*hour,true)
  assert.equal(hours[0].start,hour)
  assert.equal(hours.at(-1).end,6*hour)
})

test('weekly heading arrows flank the label and disable at the history limits',()=>{
  const calls=[]
  const document={createElement:()=>({dataset:{},children:[],setAttribute(){},
    append(...children){this.children.push(...children)},addEventListener(type,fn){this[type]=fn}})}
  const browser={quotaDeck:{stepWeek:step=>calls.push(step)}}
  vm.runInNewContext(fs.readFileSync(path.join(__dirname,'chart-view.js'),'utf8'),{window:browser, document})
  const nav=browser.quotaCharts.weekNav
  const win={periodMs:week,resetAt:week*4,label:'每周'}
  assert.equal(nav({...win,periodMs:5*hour},{codex:true},2),null)
  assert.equal(nav(win,{codex:false},2),null)
  for(const offset of [0,1,2]){
    const [left,text,right]=nav(win,{codex:true,series:{weekOffset:offset}},2).children
    assert.equal(text,['本周','上周','2 周前'][offset])
    assert.equal(left.disabled,offset===2)
    assert.equal(right.disabled,false)
    if(!left.disabled)left.click()
    if(!right.disabled)right.click()
  }
  const [older,latest,future]=nav({},{historyOnly:true},2).children
  assert.equal(latest,'最近记录周')
  assert.equal(older.disabled,false)
  assert.equal(future.disabled,true)
  const [back,title,forward]=nav(win,{codex:true},0,true).children
  assert.equal(title,'下周')
  assert.equal(back.disabled,false)
  assert.equal(forward.disabled,true)
  back.click()
  assert.deepEqual(calls,[1,-1,1,-1,-1,1])
})

test('confirmed cycle markers use official boundary time without inventing balance or double-drawing a shared boundary',()=>{
  const start = new Date(2026,11,15,8).getTime(), next = start + 3*60000
  const markers = [], at = start - 500
  charts.balanceEvents({append:m=>markers.push(m)}, {start,end:start+hour,resets:[],cycleMarkers:[
    {kind:'cycleHandoff',t:at,endedAt:start,plotAt:start},
    {kind:'cycleStartedEarly',t:next},{kind:'cycleStarted',t:start-1500},
    {kind:'cycleEnded',t:next+60000},{kind:'cycleStarted',t:next+60000}
  ]}, t=>(t-start)/60000*100, ()=>{throw Error('not a balance measurement')},
  ()=>({style:{},dataset:{},classList:new Set(),setAttribute(k,v){this[k]=v}}))
  assert.equal(markers.length,3)
  assert.match(markers[0].dataset.tooltip,/08:00:00\.000 · 旧周期结束\n.*07:59:59\.500 · 新周期开始$/)
  assert.equal(markers[0].style.left,'0%')
  assert.match(markers[1].dataset.tooltip,/08:03 · 周期内重置／新周期开始$/)
  assert.equal(markers[1].style.left,'30%')
  assert.equal(markers[1].style.height,'0%')
  assert.match(markers[2].dataset.tooltip,/08:04 · 旧周期结束／新周期开始$/)
})
