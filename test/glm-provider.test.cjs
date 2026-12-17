'use strict'
const test = require('node:test')
const assert = require('node:assert/strict')
const { mapResponse } = require('../src/extra-providers.cjs')
const { parseGlmPayload } = require('../src/quota.cjs')
const { glmConfig, mapProviderResponse, isUnmodifiedGlmExample, migrateGlmExamplePreferences, loadGlmCredential } = require('../desktop/glm-provider.cjs')

test('内置 GLM 保留旧卡片及缺失字段处理', () => {
  const samples = [
    { success: true, data: { level: 'lite', limits: [{ type: 'TOKENS_LIMIT', percentage: 47, nextResetTime: 1900000000000 }, { type: 'TIME_LIMIT', usage: 100, currentValue: 12, remaining: 88 }] } },
    { success: true, data: { limits: [{ type: 'TOKENS_LIMIT' }] } },
    { success: true, data: { level: 'lite', limits: [{ type: 'TOKENS_LIMIT', unit: 3, number: 5, usage: 500, currentValue: 15 }] } },
    { success: true, data: { limits: [{ type: 'TOKENS_LIMIT', percentage: '12.5', nextResetTime: '1900000000' }] } },
    { success: true, data: { limits: [{ type: 'TOKENS_LIMIT', percentage: -5, nextResetTime: 'bad' }, { type: 'TOKENS_LIMIT', percentage: 60 }] } },
    { success: true, data: { limits: [] } },
    { success: true, data: {} }
  ]
  for (const payload of samples) {
    const legacy = mapResponse(glmConfig, payload)
    const first = legacy.windows[0]
    assert.deepEqual(mapProviderResponse(glmConfig, payload), {
      level: legacy.planType || '',
      tokenWindow: first ? { usedPercent: first.usedPercent, resetAt: first.resetAt, periodMs: first.periodMs } : null,
      others: legacy.details || []
    })
  }
  assert.throws(() => mapProviderResponse(glmConfig, { success: false }), /查询失败/)
})

test('内置 GLM 按周期显示积分窗口，独立计算百分比和重置时间', () => {
  const payload = { success: true, data: { level: 'lite', limits: [
    { type: 'CREDIT_LIMIT', unit: 6, number: 1, currentValue: 42, usage: 200, nextResetTime: 1900000000 },
    { type: 'CREDIT_LIMIT', unit: '3', number: '5', percentage: 0 },
    { type: 'MCP_LIMIT', usage: 80, remaining: 80 }
  ] } }
  const data = mapProviderResponse(glmConfig, payload)
  assert.deepEqual(data.tokenWindow, { usedPercent: 0, periodMs: 18000000, resetAt: null })
  assert.deepEqual(data.weeklyWindow, { usedPercent: 21, periodMs: 604800000, resetAt: 1900000000000 })
  assert.deepEqual(data.others.map(item => item.type), ['MCP_LIMIT'])
  const custom = mapProviderResponse(structuredClone(glmConfig), payload)
  assert.deepEqual(custom.windows, [])
  assert.equal(custom.details.length, 3)
})

test('GLM 周窗口不冒充 5h 窗口，未知周期和无有效用量的积分保留为明细', () => {
  const data = parseGlmPayload({ success: true, data: { limits: [
    { type: 'TOKENS_LIMIT', unit: 6, number: 1, percentage: '65' },
    { type: 'CREDIT_LIMIT', unit: 3, number: 5, usage: 0, currentValue: 2 },
    { type: 'CREDIT_LIMIT', unit: 3, number: 8, percentage: 90 }
  ] } })
  assert.equal(data.tokenWindow, null)
  assert.equal(data.weeklyWindow.usedPercent, 65)
  assert.equal(data.others.length, 2)
})

test('只识别完整匹配的四个原始示例版本', () => {
  const { knownExamples } = require('../desktop/glm-example-versions.cjs')
  assert.equal(knownExamples.length, 4)
  for (const example of knownExamples) assert.equal(isUnmodifiedGlmExample(structuredClone(example)), true)
  assert.equal(isUnmodifiedGlmExample(glmConfig), true)
  // Object key order is immaterial, but every value and field is significant.
  const reordered = Object.fromEntries(Object.entries(glmConfig).reverse())
  assert.equal(isUnmodifiedGlmExample(reordered), true)
  const changes = [
    c => { c.plan.path = ['data', 'other'] },
    c => { c.details.labels.TIME_LIMIT = '自定义' },
    c => { c.success.truthy = false },
    c => { c.slots[0].optional = false },
    c => { c.slots[0].used.optional = false },
    c => { c.slots[0].used.legacyNumber = false },
    c => { c.slots[0].used.path[2].first = false },
    c => { c.slots[0].reset.optional = false },
    c => { c.slots[0].reset.legacyNumber = false },
    c => { c.slots[0].reset.path[2].first = false },
    c => { c.slots[0].reset.unit = 'unix-ms' },
    c => { c.name = 'custom' },
    c => { c.display = { daily: false } }
  ]
  for (const mutate of changes) {
    const modified = structuredClone(glmConfig)
    mutate(modified)
    assert.equal(isUnmodifiedGlmExample(modified), false)
  }
  for (const old of knownExamples.slice(0, 3)) {
    const modified = structuredClone(old)
    modified.success.truthy = false
    assert.equal(isUnmodifiedGlmExample(modified), false)
  }
})

test('GLM Key 只读取环境变量、旧 GLM 加密文件和项目文件', async () => {
  const inputs = { env: {}, readStored: async () => '', readExtra: async () => '', readFile: async () => 'GLM_API_KEY=file-value\n', projectDir: '.' }
  assert.equal((await loadGlmCredential(inputs)).key, 'file-value')
  let extraReads = 0
  inputs.readExtra = async () => { extraReads++; return 'extra-value' }
  assert.equal((await loadGlmCredential(inputs)).key, 'file-value')
  assert.equal(extraReads, 0, 'unmatched or absent example is never read')
  assert.equal(extraReads, 0, 'unattributed example key remains untouched even if the option is supplied')
  inputs.readStored = async () => 'stored-value'
  assert.equal((await loadGlmCredential(inputs)).key, 'stored-value')
  inputs.env.GLM_API_KEY = 'env-value'
  assert.equal((await loadGlmCredential(inputs)).key, 'env-value')
  inputs.env.GLM_API_KEY = ''
  inputs.readStored = async () => { throw new Error('unreadable') }
  await assert.rejects(loadGlmCredential(inputs), /unreadable/)
})


test('合并原样示例时保留旧 GLM 偏好与其他卡片', () => {
  const before = { visible: ['glm-json', 'codex'], order: ['codex', 'glm', 'glm-json'], collapsed: { glm: true, 'glm-json': false }, showMcp: true }
  const after = migrateGlmExamplePreferences(before)
  assert.deepEqual(after.visible, ['codex', 'glm'])
  assert.deepEqual(after.order, ['codex', 'glm'])
  assert.deepEqual(after.collapsed, { glm: true })
  assert.equal(after.showMcp, true)
  assert.ok(before.visible.includes('glm-json'), 'original settings are not mutated')
})
