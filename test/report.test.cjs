'use strict'

const test = require('node:test')
const assert = require('node:assert/strict')
const { reportSections, validatePng, writePng } = require('../desktop/report.cjs')
const { WEEK_MS } = require('../desktop/quota-history.cjs')

test('weekly report reuses local day splits, excludes gaps and distinguishes zero from missing', () => {
  const end = new Date(2026, 10, 12, 12).getTime()
  const win = { id: 'primary_window', resetAt: end + WEEK_MS, periodMs: WEEK_MS }
  const sample = (minutes, x) => ({ ...win, resetAt: end, interval: 60000, t: end - minutes * 60000, x })
  const samples = [sample(721, 100), sample(720, 98), sample(719, 98), sample(5, 60), sample(0, 30)]
  const [section] = reportSections({ samples, windows: [win] })
  assert.equal(section.days.length, 8)
  assert.deepEqual(section.days.slice(-3), [
    { date: '11-10', used: null, rate: null },
    { date: '11-11', used: 2, rate: 120 },
    { date: '11-12', used: 0, rate: 0 }
  ])
  assert.deepEqual(reportSections({ samples, windows: [{ ...win, resetAt: null }] }), [])
  assert.deepEqual(reportSections({ samples: [...samples, { ...win, t: end }] }), [section])
})

test('weekly report rejects invalid PNG bytes, oversized images and non-PNG paths', async () => {
  assert.throws(() => validatePng(new Uint8Array(60)), /PNG/)
  const bytes = Buffer.from('89504e470d0a1a0a0000000d49484452ffffffff000000020806000000000000000000000049454e44ae426082', 'hex')
  assert.throws(() => validatePng(bytes), /PNG/)
  await assert.rejects(writePng('invalid.txt', bytes), /扩展名/)
})
