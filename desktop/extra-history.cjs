'use strict'

const { buildSeries, WEEK_MS } = require('./quota-history.cjs')
const MAX_SAMPLES = 10080 * 3

// Extra-provider samples are transient and cleared when authorization is revoked.
function createExtraHistory() {
  const byProvider = new Map()
  return {
    clear(id) { byProvider.delete(id) },
    add(id, windows, now, interval) {
      if (!Number.isSafeInteger(now) || !Number.isSafeInteger(interval) || interval <= 0 || interval > 3600000 || !Array.isArray(windows)) return
      const samples = byProvider.get(id) || []
      for (const win of windows) {
        if (!win || typeof win.id !== 'string' || !Number.isFinite(win.usedPercent) || win.usedPercent < 0 || win.usedPercent > 100 || !Number.isFinite(win.periodMs) || win.periodMs <= 0 || win.periodMs > WEEK_MS || !Number.isFinite(win.resetAt) || now < win.resetAt - win.periodMs - 1000 || now > win.resetAt + 1000) continue
        samples.push({ id: win.id, t: now, x: 100 - win.usedPercent, resetAt: win.resetAt, periodMs: win.periodMs, interval })
      }
      byProvider.set(id, samples.slice(-MAX_SAMPLES))
    },
    series(id, win, predictRate = false, tuning) {
      if (!Number.isFinite(win?.resetAt) || !Number.isFinite(win?.periodMs) || win.periodMs <= 0 || win.periodMs > WEEK_MS) return null
      return buildSeries(byProvider.get(id) || [], win, predictRate, false, tuning)
    }
  }
}
module.exports = { createExtraHistory }
