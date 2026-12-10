'use strict'

// Native test fixture only; this Electron script is not included in the Rust package.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const { app, safeStorage } = require('electron')
const { createHistoryScopeStore } = require('../../desktop/history-scope.cjs')
const { loadSamples } = require('../../desktop/quota-history.cjs')

const root = process.env.QD_HISTORY_TEST_ROOT
const phase = process.env.QD_HISTORY_TEST_PHASE
if (!root || !path.isAbsolute(root) || !['seed', 'verify'].includes(phase))
  throw new Error('Explicit temporary fixture directory and phase required')
const profile = path.join(root, phase === 'seed' ? 'electron-first' : 'rust-first')
if (phase === 'seed') fs.mkdirSync(profile, { recursive: true })
app.setPath('userData', profile)
const who = { workspaceId: 'test-workspace', userId: 'test-member' }
const other = { ...who, userId: 'other-member' }
const otherWorkspace = { ...who, workspaceId: 'other-workspace' }
const file = path.join(profile, 'quota-history.jsonl')

app.whenReady().then(async () => {
  const store = createHistoryScopeStore(path.join(profile, 'history-scope.enc'), safeStorage)
  if (phase === 'seed') {
    const t = Date.now() - 120_000
    const row = (historyScope, usedPercent) => ({
      provider: 'codex', timestampMs: t, sampleIntervalMs: 60000, historyScope,
      data: { planType: 'plus', credits: 1,
        windows: [{id:'primary_window', usedPercent, resetAt: t + 600_000, periodMs: 18000000}] },
    })
    const rows = [row(await store.forAccount(who), 10), row(await store.forAccount(other), 70),
      row(await store.forAccount(otherWorkspace), 85), row(undefined, 90)]
    fs.writeFileSync(file, rows.map(x => JSON.stringify(x)).join('\n') + '\n', {flag:'wx'})
  } else {
    const since = Date.now() - 24 * 3600_000
    const scope = await store.forExistingAccount(who)
    const samples = await loadSamples(file, since, Date.now(), scope)
    assert.deepEqual(samples.map(x => x.x), [75])
    const unrelated = await store.forExistingAccount(other)
    assert.deepEqual(await loadSamples(file, since, Date.now(), unrelated), [])
    assert.equal(JSON.parse(fs.readFileSync(file, 'utf8').trim()).data.planType, 'plus')
  }
  app.quit()
}).catch(error => {
  console.error(error)
  app.exit(1)
})
