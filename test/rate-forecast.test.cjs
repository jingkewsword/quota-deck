'use strict'
const assert = require('node:assert/strict')
const { test } = require('node:test')
const { buildSeries, samplesFrom, WEEK_MS } = require('../desktop/quota-history.cjs')
const { predictedRates } = require('../desktop/quota-format.js')
const { normalizePreferences, applyPreferencesPatch } = require('../desktop/preferences.cjs')
const HOUR = 3600000
const today = new Date(2026,11,10).getTime()
const date = (d,h=0) => new Date(2026,11,10+d,h).getTime()
const window = { id:'primary_window', resetAt:date(3), periodMs:WEEK_MS }
const series = (samples, mode, planType='plus') => buildSeries(samples,window,false,{ mode, planType }).rateProfile
const area = points => points.slice(1).reduce((n,p,i)=>n+(p[0]-points[i][0])*(p[1]+points[i][1])/2/HOUR,0)
const maxHour = points => { const d=new Date(points.reduce((max,p)=>p[1]>max[1]?p:max)[0]);return d.getHours()+d.getMinutes()/60 }
function fixtures(shapes, plan='plus', cap=false) {
  const out=[]
  for (const [day,peaks] of shapes) {
    const midnight=date(day)
    let x=98
    for (let i=0;i<=96;i++) {
      const t=midnight+i*HOUR/4
      if (peaks.includes(i/4)) x-=2
      const resetAt=t<window.resetAt-WEEK_MS?window.resetAt-WEEK_MS:window.resetAt
      out.push({id:window.id,resetAt,periodMs:WEEK_MS,x,t,interval:HOUR/4,planType:plan,shortCapped:cap})
    }
  }
  out.push({id:window.id,resetAt:window.resetAt,periodMs:WEEK_MS,x:50,t:today,interval:HOUR/4,planType:plan})
  return out.sort((a,b)=>a.t-b.t)
}
test('four modes migrate legacy preferences and survive unrelated edits',()=>{
  assert.equal(normalizePreferences({}).rateForecastMode,'simple')
  assert.equal(normalizePreferences({showRecommended:false}).rateForecastMode,'off')
  assert.equal(normalizePreferences({predictRate:true}).rateForecastMode,'simple')
  const daily=applyPreferencesPatch({}, {rateForecastMode:'daily'})
  assert.equal(daily.rateForecastMode,'daily')
  assert.equal(applyPreferencesPatch(daily,{rateForecastMode:'unknown',theme:'light'}).rateForecastMode,'daily')
  assert.equal(applyPreferencesPatch(daily,{rateForecastMode:'off'}).showRecommended,false)
})
test('daily mode places yesterday’s demand at the same hour and divides remaining quota by day',()=>{
  const profile=series(fixtures([[-1,[17,17.25]]]),'daily')
  assert.ok(profile)
  const points=predictedRates(profile,today,date(2),40)
  assert.ok(Math.abs(maxHour(points)-17)<0.6)
  assert.ok(Math.abs(area(points)-40)<1e-9)
  for(const day of [0,1]) assert.ok(Math.abs(area(points.filter(p=>p[0]>=date(day)&&p[0]<=date(day+1)))-20)<1e-9)
})
test('after the peak the same-day tail is flat and tomorrow keeps its normal peak',()=>{
  const profile=series(fixtures([[-1,[17,17.25]]]),'daily')
  const points=predictedRates(profile,date(0,21),date(2),27)
  assert.ok(Math.abs(area(points)-27)<1e-9)
  assert.ok(points.filter(p=>p[0]<date(1)).every(p=>Math.abs(p[1]-1)<1e-9))
  assert.ok(Math.abs(maxHour(points.filter(p=>p[0]>date(1)))-17)<0.6)
})
test('complex mode needs repeated evidence for two separate peaks',()=>{
  const repeat=fixtures([[-3,[10,10.25,16,16.25]],[-2,[10,10.25,16,16.25]],[-1,[10,10.25,16,16.25]]])
  const profile=series(repeat,'complex')
  assert.deepEqual(profile.peaks.map(p=>Math.round(p.hour)).sort((a,b)=>a-b),[10,16])
  assert.equal(series(repeat,'daily').peaks.length,1)
  assert.equal(series(fixtures([[-1,[10,16]]]),'complex').peaks.length,1)
})
test('period, plan changes and capped intervals do not train a fabricated peak',()=>{
  assert.equal(series(fixtures([[-1,[17]]],'pro'),'daily','plus'),null)
  assert.equal(series(fixtures([[-1,[17]]],'plus',true),'daily'),null)
  const f=fixtures([[-1,[17]]])
  assert.equal(series(f,'off'),null)
  assert.equal(buildSeries(f,{...window,periodMs:5*HOUR},false,{mode:'complex',planType:'plus'}).rateProfile,null)
  assert.equal(samplesFrom({provider:'codex',timestampMs:today,data:{planType:'plus', windows:[
    {...window,usedPercent:40},
    {id:'secondary_window',periodMs:5*HOUR,resetAt:today+HOUR,usedPercent:100}
  ]}})[0].shortCapped,true)
})
test('complex mode learns day type only after observing two weekends',()=>{
  const history=[]
  for(let d=-14;d<0;d++){
    const day=new Date(date(d)).getDay()
    history.push([d,[9,9.25,9.5,9.75].concat(day===0||day===6 ? [10,10.25,10.5,10.75,11,11.25] : [])])
  }
  const profile=series(fixtures(history),'complex')
  assert.ok(profile.weekend.scale > profile.weekday.scale * 1.4)
  const future=predictedRates(profile,today,date(3),35)
  assert.ok(Math.abs(area(future)-35)<1e-9)
  assert.ok(future.every(p=>p[1]>=0))
  assert.equal(series(fixtures(history.slice(-6)),'complex').weekend, undefined)
})
test('cadence is anchored on recent observed heavy days',()=>{
  const h=[]
  for(let i=-8;i<0;i++) h.push([i,[-7,-4,-1].includes(i) ? [22,22.25,22.5,22.75] : [11]])
  const profile=series(fixtures(h),'complex')
  assert.equal(profile.cadence.days,3)
  assert.equal(Math.round(profile.cadence.peaks[0].hour),22)
  const future=predictedRates(profile,today,date(3),30)
  const onBoundary=t=>[date(0),date(1),date(2),date(3)].includes(t)
  const highest=future.filter(p=>!onBoundary(p[0])).reduce((m,p)=>p[1]>m[1]?p:m)
  assert.ok(highest[0]>=date(2))
  assert.ok(Math.abs(new Date(highest[0]).getHours()-22)<=1)
})
test('a midnight peak survives changing the local date, including after a quiet interval',()=>{
  const points=predictedRates({calendar:true,peaks:[{hour:0,weight:1}],width:2.5},date(0,19),date(1,6),12)
  const midnight=points.filter(p=>p[0]===date(1))
  assert.equal(midnight.length,2)
  assert.ok(midnight.every(p=>p[1]>points[0][1]))
  assert.ok(Math.abs(area(points)-12)<1e-9)
})

test('simple restores the exact original wavy rate line and falls back with sparse history',()=>{
  const samples=fixtures([[-3,[17,17.25]],[-2,[17,17.25]],[-1,[17,17.25]]])
  const legacy=buildSeries(samples,window,true).rateProfile
  const simple=series(samples,'simple')
  assert.ok(legacy)
  assert.deepEqual(simple,legacy)
  const rates=predictedRates(simple,today,date(2),40)
  assert.deepEqual(rates,predictedRates(legacy,today,date(2),40))
  assert.ok(Math.max(...rates.map(p=>p[1]))>Math.min(...rates.map(p=>p[1])))
  assert.equal(series(samples.slice(-1),'simple'),null)
  assert.equal(series(samples,'off'),null)
})
