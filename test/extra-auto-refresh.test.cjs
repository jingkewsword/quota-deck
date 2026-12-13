'use strict'

const test = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const vm = require('node:vm')
const os = require('node:os')
const { createExtraNetworkGuard } = require('../desktop/extra-network-guard.cjs')
const { resolveAddresses } = require('../src/extra-providers.cjs')
const { requestIdentity } = require('../desktop/extra-request-identity.cjs')

// Exercise the actual desktop orchestration with synthetic dependencies; no
// Electron process, credentials, user data or real network are involved.
function harness() {
  const source = fs.readFileSync(path.join(__dirname, '../desktop/main.cjs'), 'utf8')
  const begin = source.indexOf('function refreshExtraAutomatically(')
  const end = source.indexOf('\n// Extra providers never hold', begin)
  assert.ok(begin >= 0 && end > begin)
  const config = { id: 'fixture' }
  const context = {
    collector: null, extraCooldowns: new WeakMap(), withRetries: require('../src/retry.cjs').withRetries,
    following: () => false, config, AbortController, Map, Date, Promise,
    shutdownStarted: false, keySaving: false, keyDialogProvider: null,
    extraConfigError: null, extraConfigTransition: false, blockedExtraIds: new Set(),
    automaticExtraRefreshes: new Map(), automaticCredentialIdentities: new Map(), extraRevisions: new Map(), manualExtraTests: new Set(), deferredExtraRefreshes: new Map(),
    extraProviders: [config], providers: {}, intervalMinutes: 5, displayOverrides: {},
    providerId: value => value.id, knownConfig: value => value === config,
    currentCredential: async () => ({ credential: 'synthetic-key', source: 'fixture' }),
    process: { platform: 'linux' }, resolveAddresses: async () => ['8.8.8.8'],
    networkGuard: { check: async () => true }, approvalStore: { read: async () => null },
    approvalIdentity: (_config, value) => ({ credential: value }),
    requestIdentity: value => JSON.stringify(value),
    requestJson: async () => ({ used: 10 }), mapResponse: (_config, payload) => ({ windows: [{ usedPercent: payload.used }] }),
    effectiveDisplay: () => ({ balance: false, rate: false }), extraHistory: { clear() {}, add() {} },
    publish() {}, appendHistory: async () => {}, extraReloadTail: Promise.resolve()
  }
  vm.runInNewContext(source.slice(begin, end), context)
  return context
}

test('自动查询无确认，失败可见且再次刷新恢复', async () => {
  const h = harness()
  let options
  await h.refreshExtraAutomatically(h.config, async (_config, _key, value) => { options = value; return { used: 42 } })
  assert.deepEqual(Array.from(options.approvedAddresses), ['8.8.8.8'])
  assert.equal(h.providers.fixture.data.windows[0].usedPercent, 42)
  await h.refreshExtraAutomatically(h.config, async () => { throw new Error('synthetic failure') })
  assert.equal(h.providers.fixture.error, 'synthetic failure')
  await h.refreshExtraAutomatically(h.config, async () => ({ used: 12 }))
  assert.equal(h.providers.fixture.error, null)
  assert.equal(h.providers.fixture.data.windows[0].usedPercent, 12)
})

test('旧版缺省私网配置迁移并自动查询，地址变化不会发送凭据', async () => {
  const h = harness()
  h.process.platform = 'win32'
  h.config.request = { url: 'https://example.com/usage' }
  h.config.auth = { env: 'EXAMPLE_KEY', header: 'Authorization' }
  const dir = await fs.promises.mkdtemp(path.join(os.tmpdir(), 'quota-private-migration-'))
  h.networkGuard = createExtraNetworkGuard(dir)
  h.approvalStore.read = async () => ({ config: requestIdentity(h.config), addresses: ['10.1.2.3'] })
  let ip = '10.1.2.3', sent = 0
  h.resolveAddresses = (config, options) => resolveAddresses(config, { ...options, resolve4: async () => [ip] })
  const transport = async (_config, _key, options) => {
    assert.equal(options.allowPreviouslyApprovedPrivate, true)
    assert.equal(options.approvedAddresses[0], '10.1.2.3')
    sent++
    return { used: 4 }
  }
  await h.refreshExtraAutomatically(h.config, transport)
  assert.equal(sent, 1)
  h.networkGuard = createExtraNetworkGuard(dir)
  ip = '10.1.2.4'
  await h.refreshExtraAutomatically(h.config, transport)
  assert.equal(sent, 1)
  assert.match(h.providers.fixture.error, /解析地址已变化/)
  h.config.request.allowPrivate = false
  await h.refreshExtraAutomatically(h.config, transport)
  assert.equal(sent, 1)
  assert.match(h.providers.fixture.error, /非公网/)
})

test('Linux 内置 GLM 可以通过测试连接重建绑定并恢复自动刷新', async () => {
  const h = harness()
  h.config.id = 'glm'
  h.config.request = { url: 'https://example.com/usage' }
  h.config.auth = { env: 'GLM_API_KEY', header: 'Authorization' }
  h.providerId = value => value.id
  h.glmConfig = h.config
  h.adaptGlm = value => value
  h.revokeExtra = id => {
    h.automaticExtraRefreshes.get(id)?.controller.abort()
    h.automaticExtraRefreshes.delete(id)
    h.extraRevisions.set(id, (h.extraRevisions.get(id) || 0) + 1)
  }
  const dir = await fs.promises.mkdtemp(path.join(os.tmpdir(), 'quota-glm-rebind-'))
  h.networkGuard = createExtraNetworkGuard(dir)
  let ip = '8.8.8.8', sent = 0
  h.resolveAddresses = async () => [ip]
  h.requestJson = async () => { sent++; return { used: 7 } }
  await h.refreshExtraAutomatically(h.config)
  ip = '8.8.4.4'
  await h.refreshExtraAutomatically(h.config)
  assert.equal(sent, 1)
  assert.match(h.providers.glm.error, /测试连接/)
  await h.testExtraConnection(h.config)
  assert.equal(sent, 2)
  assert.equal(h.providers.glm.error, null)
  h.networkGuard = createExtraNetworkGuard(dir)
  await h.refreshExtraAutomatically(h.config)
  assert.equal(sent, 3)
})

test('测试连接期间配置失效会中止绑定并阻止并发自动请求', async () => {
  const h = harness()
  h.config.id = 'glm'
  h.glmConfig = h.config
  h.revokeExtra = id => h.extraRevisions.set(id, (h.extraRevisions.get(id) || 0) + 1)
  let release, entered
  const started = new Promise(resolve => { entered = resolve })
  h.networkGuard.rebind = async (_id, _config, _addresses, current) => {
    entered()
    await new Promise(resolve => { release = resolve })
    return current()
  }
  let requests = 0
  h.requestJson = async () => { requests++; return { used: 1 } }
  const pending = h.testExtraConnection(h.config)
  await started
  assert.equal(await h.refreshExtraAutomatically(h.config), undefined)
  h.extraRevisions.set('glm', h.extraRevisions.get('glm') + 1)
  release()
  await pending
  assert.equal(requests, 0)
})

for (const dnsFails of [false, true]) {
  test(`保存密钥与测试连接重叠后只使用新密钥刷新一次（旧 DNS ${dnsFails ? '失败' : '完成'}）`, async () => {
    const h = harness()
    h.config.id = 'glm'
    h.glmConfig = h.config
    h.adaptGlm = value => value
    h.revokeExtra = id => {
      h.automaticExtraRefreshes.get(id)?.controller.abort()
      h.automaticExtraRefreshes.delete(id)
      h.extraRevisions.set(id, (h.extraRevisions.get(id) || 0) + 1)
    }
    let releaseDns, rejectDns, dnsStarted, calls = 0, secret = 'old-key'
    const started = new Promise(resolve => { dnsStarted = resolve })
    h.resolveAddresses = () => {
      if (++calls === 1) return new Promise((resolve, reject) => { releaseDns = resolve; rejectDns = reject; dnsStarted() })
      return Promise.resolve(['8.8.8.8'])
    }
    h.networkGuard.rebind = async () => true
    const sent = [], published = []
    h.currentCredential = async () => ({ credential: secret, source: 'fixture' })
    h.requestJson = async (_config, credential) => { sent.push(credential); return { used: 7 } }
    h.publish = () => published.push(h.providers.glm?.error)
    const manual = h.testExtraConnection(h.config)
    await started
    h.keySaving = true
    h.keyDialogProvider = h.config
    h.revokeExtra('glm')
    secret = 'new-key'
    h.providers.glm = { data: null, error: null }
    h.keySaving = false
    h.keyDialogProvider = null
    assert.equal(h.refreshExtraAutomatically(h.config), undefined)
    assert.equal(h.refreshExtraAutomatically(h.config), undefined)
    if (dnsFails) rejectDns(new Error('synthetic old DNS failure'))
    else releaseDns(['8.8.8.8'])
    await manual
    assert.deepEqual(sent, ['new-key'])
    assert.equal(h.providers.glm.error, null)
    assert.equal(published.includes('synthetic old DNS failure'), false)
    assert.equal(h.deferredExtraRefreshes.size, 0)
  })
}

test('较早测试结束不会解除后一次测试的并发保护', async () => {
  const h = harness()
  h.config.id = 'glm'
  h.glmConfig = h.config
  h.adaptGlm = value => value
  h.revokeExtra = id => {
    h.automaticExtraRefreshes.get(id)?.controller.abort()
    h.automaticExtraRefreshes.delete(id)
    h.extraRevisions.set(id, (h.extraRevisions.get(id) || 0) + 1)
  }
  let resolveFirst, releaseSecond, enterSecond, enterFirst, rebindCount = 0
  const firstStarted = new Promise(resolve => { enterFirst = resolve })
  const secondStarted = new Promise(resolve => { enterSecond = resolve })
  h.networkGuard.rebind = async () => {
    if (++rebindCount === 2) { enterSecond(); await new Promise(resolve => { releaseSecond = resolve }) }
    return true
  }
  h.requestJson = () => new Promise(resolve => { resolveFirst = resolve; enterFirst() })
  const first = h.testExtraConnection(h.config)
  await firstStarted
  const second = h.testExtraConnection(h.config)
  await secondStarted
  resolveFirst({ used: 1 })
  await first
  assert.equal(h.manualExtraTests.has('glm'), true)
  h.requestJson = async () => ({ used: 2 })
  releaseSecond()
  await second
  assert.equal(h.manualExtraTests.has('glm'), false)
})

test('读取失败或凭据缺失后清空之前的图表样本', async () => {
  const h = harness()
  let clears = 0
  h.extraHistory.clear = () => { clears++ }
  await h.refreshExtraAutomatically(h.config, async () => ({ used: 1 }))
  await h.refreshExtraAutomatically(h.config, async () => { throw new Error('unexpected') }, async () => { throw new Error('unreadable') })
  assert.equal(clears, 1)
  assert.equal(h.providers.fixture.data, null)
  await h.refreshExtraAutomatically(h.config, async () => ({ used: 2 }), async () => ({ credential: 'new-key', source: 'fixture' }))
  await h.refreshExtraAutomatically(h.config, async () => { throw new Error('unexpected') }, async () => ({ credential: '', source: 'fixture' }))
  assert.equal(clears, 2)
  assert.equal(h.providers.fixture.data, null)
})

test('生产自动路径在 DNS 或环境变量目标变化时不会发送凭据', async () => {
  const h = harness()
  h.config.request = { url: 'https://example.com/usage' }
  h.config.auth = { env: 'EXAMPLE_KEY', header: 'Authorization' }
  const dir = await fs.promises.mkdtemp(path.join(os.tmpdir(), 'quota-auto-guard-test-'))
  h.networkGuard = createExtraNetworkGuard(dir)
  let sent = 0
  const transport = async () => { sent++; return { used: 1 } }
  await h.refreshExtraAutomatically(h.config, transport)
  assert.equal(sent, 1)
  h.networkGuard = createExtraNetworkGuard(dir)
  h.resolveAddresses = async () => ['10.1.2.3']
  await h.refreshExtraAutomatically(h.config, transport)
  assert.equal(sent, 1)
  assert.match(h.providers.fixture.error, /解析地址已变化/)
  h.resolveAddresses = async () => ['8.8.8.8']
  h.config.request.url = 'https://other.example/usage'
  await h.refreshExtraAutomatically(h.config, transport)
  assert.equal(sent, 1)
  assert.match(h.providers.fixture.error, /请求目标或认证方式已变化/)
})

test('配置或凭据变化使异步读取和旧响应失效', async () => {
  const h = harness()
  let releaseRead
  let requests = 0
  const pendingRead = h.refreshExtraAutomatically(h.config, async () => { requests++; return { used: 1 } }, () => new Promise(resolve => { releaseRead = resolve }))
  h.extraRevisions.set('fixture', 1)
  h.automaticExtraRefreshes.get('fixture').controller.abort()
  releaseRead({ credential: 'synthetic-key', source: 'fixture' })
  await pendingRead
  assert.equal(requests, 0)
  let releaseResponse
  const pendingResponse = h.refreshExtraAutomatically(h.config, () => new Promise(resolve => { releaseResponse = resolve }))
  await new Promise(resolve => setImmediate(resolve))
  h.extraRevisions.set('fixture', 2)
  h.automaticExtraRefreshes.get('fixture').controller.abort()
  releaseResponse({ used: 99 })
  await pendingResponse
  assert.equal(h.providers.fixture, undefined)
  await h.refreshExtraAutomatically(h.config, async () => ({ used: 2 }))
  assert.equal(h.providers.fixture.data.windows[0].usedPercent, 2)
  await h.refreshExtraAutomatically(h.config, async () => { throw new Error('offline') }, async () => ({ credential: 'new-key', source: 'fixture' }))
  assert.equal(h.providers.fixture.data, null, 'a changed credential cannot retain an old snapshot')
})

test('只读跟随禁止后台刷新和连接测试接触凭据或网络', async () => {
  const h = harness()
  h.following = () => true
  let attempts = 0
  h.currentCredential = h.requestJson = h.resolveAddresses = async () => { attempts++ }
  await h.refreshExtraAutomatically(h.config)
  await h.testExtraConnection(h.config)
  assert.equal(attempts, 0)
})
