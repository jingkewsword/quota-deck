'use strict'

const { test } = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs/promises')
const path = require('node:path')
const os = require('node:os')
const { execFileSync } = require('node:child_process')
const { appendSample } = require('../desktop/quota-history.cjs')
const { fetchQuota, readHistoryIdentity } = require('../src/quota.cjs')
const { encode } = require('../desktop/collector.cjs')

async function directory(t) {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'qd-synthetic-'))
  t.after(() => fs.rm(dir, { recursive: true, force: true }))
  return dir
}

function login(member) {
  const claim = { chatgpt_account_id: 'test-workspace', chatgpt_user_id: member }
  const token = Buffer.from(JSON.stringify({ 'https://api.openai.com/auth': claim })).toString('base64url')
  return JSON.stringify({ tokens: { access_token: 'test-secret', account_id: 'test-workspace', id_token: 'a.' + token + '.b' } })
}

test('authentication uses only the selected directory, even if that file is missing', async () => {
  for (const [env, root] of [
    [{ QUOTA_DECK_HOME_DIR: 'isolated', CODEX_HOME: 'custom' }, 'isolated/.codex'],
    [{ CODEX_HOME: 'custom' }, 'custom'],
    [{}, 'default/.codex']
  ]) {
    const paths = []
    await assert.rejects(readHistoryIdentity({ env, home: 'default', readFile: async file => { paths.push(file); throw new Error() } }))
    assert.deepEqual(paths, [path.join(root, 'auth.json')])
  }
})

test('switch during a request or queued write discards the old result and does not leak login data', async t => {
  const file = path.join(await directory(t), 'history')
  let member = 'first', current, active
  const ctx = {
    home: 'synthetic', skipGlm: true, readFile: async () => login(member),
    onCodexAccount: value => { active = value },
    onCodexVerified: check => { current = check },
    fetch: async () => ({ ok: true, json: async () => ({ rate_limit: { primary_window: { used_percent: 31 } } }) })
  }
  const { codex } = await fetchQuota(ctx)
  assert.equal(codex.error, null)
  assert.doesNotMatch(JSON.stringify(codex), /test-secret|test-workspace|first/)
  member = 'second'
  assert.equal(await appendSample(file, { provider: 'codex', data: codex.data }, current), 'changed')
  assert.equal(await fs.readFile(file, 'utf8'), '')
  const result = await fetchQuota({ ...ctx, fetch: () => { member = 'third'; return ctx.fetch() } })
  assert.equal(result.codex.data, null)
  assert.equal(active, null)
})

test('only transient errors retry, and unauthorized results clear the active account', async () => {
  for (const status of [400, 401, 403, 429, 502, 503]) {
    let active, calls = 0
    const delays = []
    const { codex } = await fetchQuota({
      home: 'synthetic', skipGlm: true, attempts: Infinity, sleep: async ms => delays.push(ms),
      readFile: async () => login('first'), onCodexAccount: value => { active = value },
      fetch: async () => { calls++; return { ok: false, status } }
    })
    assert.equal(calls, status >= 500 ? 3 : 1)
    assert.deepEqual(delays, status >= 500 ? [2000, 4000] : [])
    assert.equal(active === null, status === 401 || status === 403)
    assert.equal(codex.data, null)
  }
})

test('429 Retry-After survives a refresh while still checking the current account', async () => {
  for (const header of ['600', new Date(Date.now() + 600000).toUTCString()]) {
    let calls = 0, member = 'first', active
    const ctx = {
      home: 'synthetic', skipGlm: true, codexCooldown: {}, readFile: async () => login(member),
      onCodexAccount: value => { active = value },
      fetch: async () => { calls++; return { ok: false, status: 429, headers: { get: () => header } } }
    }
    await fetchQuota(ctx)
    member = 'second'
    assert.match((await fetchQuota(ctx)).codex.error, /429/)
    assert.equal(active.userId, member)
    assert.equal(calls, 1)
    ctx.codexCooldown.until = Date.now() - 1
    await fetchQuota(ctx)
    assert.equal(calls, 2)
  }
})

test('partial lines survive appends and throttling respects provider, scope, changes and the 30s boundary', async t => {
  const file = path.join(await directory(t), 'history')
  const record = { timestampMs: 1, provider: 'codex', historyScope: 'one', data: { credits: 2 } }
  for (const tail of ['{"t":', '{}', '{}\r\n']) {
    await fs.writeFile(file, tail)
    assert.equal(await appendSample(file, record), 'saved')
    assert.equal(await fs.readFile(file, 'utf8'), tail + (tail.endsWith('\n') ? '' : '\n') + JSON.stringify(record) + '\n')
  }
  assert.equal(await appendSample(file, { ...record, provider: 'glm' }), 'saved')
  assert.equal(await appendSample(file, { ...record, historyScope: 'two' }), 'saved')
  assert.equal(await appendSample(file, { ...record, timestampMs: 30000 }), 'duplicate')
  assert.equal(await appendSample(file, { ...record, timestampMs: 30001 }), 'saved')
  assert.equal(await appendSample(file, { ...record, timestampMs: 30002, data: { credits: 1 } }), 'saved')
})

test('only the owner records successful polls, late callbacks do not roll back time and old snapshots stay local', async t => {
  const dir = await directory(t)
  // Process exit releases the real lock, as in the desktop app.
  execFileSync(process.execPath, ['-e', `
    const assert = require('node:assert/strict')
    const fs = require('node:fs/promises')
    const file = require('node:path').join(process.argv[1], 'quota-last-poll-v1')
    const owner = require('./desktop/collector.cjs').createCollector(process.argv[1], () => ({}))
    ;(async () => {
      await owner.recordPoll(101, 10)
      await assert.rejects(fs.stat(file))
      await owner.acquire()
      assert.equal(await owner.nextPoll(100), 0)
      await Promise.all([owner.recordPoll(90, 10), owner.recordPoll(100, 1), owner.recordPoll(80, 5)])
      assert.deepEqual(JSON.parse(await fs.readFile(file)), { v: 1, at: 100, minutes: 1 })
      assert.equal(await owner.nextPoll(101), 60100)
      assert.equal(await owner.nextPoll(60100), 0)
      assert.equal(await owner.nextPoll(99), 0)
      for (const minutes of [0, 61, 1.1, '5']) {
        await fs.writeFile(file, JSON.stringify({v:1, at:100, minutes}))
        assert.equal(await owner.nextPoll(101), 0)
      }
      await fs.writeFile(file, '{')
      assert.equal(await owner.nextPoll(101), 0)
    })()
  `, dir], { cwd: path.join(__dirname, '..') })
  const glm = { stale: true, dataAt: 100, data: { tokenWindow: { usedPercent: 31 } } }
  assert.equal(encode({ glm }, [], 1, 101).glm, null)
})

test('automatic takeover delays queries, manual takeover and cold start query immediately', async () => {
  const main = await fs.readFile(path.join(__dirname, '../desktop/main.cjs'), 'utf8')
  const script = main.slice(main.indexOf('async function refresh(context'), main.indexOf('function refreshNow()'))
  for (const [wasFollower, manual, expected] of [[true, false, 0], [true, true, 1], [false, false, 1]]) {
    let calls = 0
    const h = {
      wasFollower, takeoverDue: 0, demo: false, smoke: false, refreshing: false, shutdownStarted: false,
      intervalMinutes: 5, refreshAfterCurrent: false, following: () => true,
      collector: { acquire: async () => true, nextPoll: async () => 1000 },
      historyFile: '', historyScopeStore: {}, providers: { glm: { dataAt: 50, stale: true } }, samples: [],
      fetchedAt: null, codexHistory: async () => ({ samples: [], provider: { dataAt: 30, stale: true } }),
      publish() {}, resetFollowedData() {}, reloadExtraProviders() {}, scheduleNextRefresh() {},
      refreshExtraAutomatically() {}, glmConfig: {}, extraProviders: [], buildContext() {}, activateCodexHistory() {},
      fetchQuota: async () => { calls++; return { codex: { error: 'offline' } } }, process: { env: {} }
    }
    require('node:vm').runInNewContext(script, h)
    await h.refresh(undefined, manual)
    assert.equal(calls, expected)
    assert.equal(h.takeoverDue, expected ? 0 : 1000)
    if (!expected) {
      assert.equal(h.fetchedAt, 50)
      await h.refresh(undefined, true)
      assert.equal(calls, 1)
    }
  }
})
