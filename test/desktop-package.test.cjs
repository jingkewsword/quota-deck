'use strict'

const { test } = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs/promises')
const os = require('node:os')
const path = require('node:path')
const { spawnSync } = require('node:child_process')

test('桌面构建包含历史账号隔离模块', async t => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'quota-package-test-'))
  t.after(() => fs.rm(dir, { recursive: true, force: true }))
  const script = path.join(__dirname, '..', 'scripts', 'build-desktop.mjs')
  const result = spawnSync(process.execPath, [script, `--output=${dir}`], { encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr)
  const staged = path.join(dir, 'app', 'desktop', 'history-scope.cjs')
  assert.equal(typeof require(staged).createHistoryScopeStore, 'function')
  assert.equal(typeof require(path.join(dir, 'app', 'desktop', 'diagnostics.cjs')).createDiagnostics, 'function')
  const bounded = path.join(dir, 'app', 'desktop', 'bounded-key-file.cjs')
  assert.equal(typeof require(bounded).readEncryptedKeyFile, 'function')
  const glm = path.join(dir, 'app', 'desktop', 'glm-provider.cjs')
  const { glmConfig, mapProviderResponse } = require(glm)
  const sample = { success: true, data: { limits: [{ type: 'CREDIT_LIMIT', unit: 6, number: 1, percentage: 25 }] } }
  assert.equal(mapProviderResponse(glmConfig, sample).weeklyWindow.usedPercent, 25)
  assert.equal(typeof require(path.join(dir, 'app', 'desktop', 'extra-key-store.cjs')).createExtraKeyStore, 'function')
  assert.equal(typeof require(path.join(dir, 'app', 'desktop', 'extra-history.cjs')).createExtraHistory, 'function')
  assert.equal(typeof require(path.join(dir, 'app', 'desktop', 'extra-display-store.cjs')).createExtraDisplayStore, 'function')
})
