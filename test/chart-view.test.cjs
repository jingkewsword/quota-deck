'use strict'

const test = require('node:test')
const assert = require('node:assert/strict')
const charts = require('../desktop/chart-view.js')
const { predictedRates } = require('../desktop/quota-format.js')
const { normalizePreferences, applyPreferencesPatch } = require('../desktop/preferences.cjs')
const hour = 3600000, week = 168 * hour

test('weekly header is conditional, and consumed or expired coupons never shorten the next cycle',()=>{
  const win={periodMs:week,resetAt:week}, options={codex:true,credits:2,creditExpiries:[week,14*hour,10*hour]}
  assert.equal(charts.credit(win,options,6*hour),10*hour)
  assert.equal(charts.credit(win,options,10*hour),14*hour)
  assert.equal(charts.credit(win,options,14*hour),null)
  assert.equal(charts.credit(win,{...options,credits:0},6*hour),null)
  assert.equal(charts.credit({periodMs:5*hour,resetAt:11*hour},options,7*hour),null)
  assert.equal(charts.credit(win,{...options,codex:false},6*hour),null)
})

test('coupon clipping preserves the full-cycle budget and interpolates shortened segments by time', () => {
  const actual = predictedRates(null, 0, week, 84)
  assert.deepEqual(charts.clipGuide(actual, hour), [[0, 0.5], [hour, 0.5]])
  assert.deepEqual(actual, [[0, 0.5], [week, 0.5]])
  const guide = charts.clipGuide([[0, 2], [hour, 4], [2 * hour, 8]], 1.25 * hour)
  assert.equal(charts.guideRate(guide, hour), 4)
  assert.equal(charts.guideRate(guide, 1.125 * hour), 4.5)
  assert.equal(charts.guideRate(guide, 2 * hour), 5)
  const selected = applyPreferencesPatch(normalizePreferences(), { untilExpiry: true })
  assert.equal(normalizePreferences(selected).untilExpiry, true)
  assert.equal(applyPreferencesPatch(selected, { untilExpiry: 0 }).untilExpiry, true)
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

test('auto fit keeps the measured width, respects the work area and ignores stale dimensions', () => {
  const { fitBounds } = require('../desktop/widget-fit.cjs')
  const area = { x: -1920, y: -100, width: 1920, height: 1000 }
  const win = { x: -440, y: 430, width: 400, height: 420 }
  const view = { viewportWidth: 320, viewportHeight: 336, height: 760 }
  assert.deepEqual(fitBounds(win, area, view, 1.25), { ...win, y: 150, height: 750 })
  assert.deepEqual(fitBounds(win, area, { ...view, height: 90 }, 1.25), { ...win, height: 180 })
  assert.equal(fitBounds(win, area, { ...view, viewportWidth: 318 }, 1.25), null)
  assert.equal(fitBounds(win, area, { ...view, height: NaN }, 1.25), null)
  assert.equal(fitBounds(win, area, view, 1), null)
  const prefs = applyPreferencesPatch(normalizePreferences(), { floatingFooter: false })
  assert.equal(normalizePreferences(prefs).floatingFooter, false)
})
