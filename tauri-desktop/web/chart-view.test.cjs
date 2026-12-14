const test = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs'), path = require('node:path'), vm = require('node:vm')
const window = { QuotaFormat:require('../../desktop/quota-format.js') }
vm.runInNewContext(fs.readFileSync(path.join(__dirname,'chart-view.js'),'utf8'), {window})
const charts = window.quotaCharts, hour = 3600000, week = 168*hour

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
  assert.equal(charts.until(plot,17*hour).projection.depleted,true)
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
