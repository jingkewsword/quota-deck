'use strict'

const path = require('node:path')
const { parseGlmPayload } = require('../src/quota.cjs')
const { mapResponse } = require('../src/extra-providers.cjs')
const example = require('./extra-example.cjs')
const { knownExamples } = require('./glm-example-versions.cjs')

// The stable card ID and stored key remain unchanged for existing installations.
const glmConfig = Object.freeze(structuredClone(example))

function canonical(value) {
  if (Array.isArray(value)) return value.map(canonical)
  if (value && typeof value === 'object') return Object.fromEntries(Object.keys(value).sort().map(key => [key, canonical(value[key])]))
  return value
}
function isUnmodifiedGlmExample(config) {
  const candidate = JSON.stringify(canonical(config))
  return knownExamples.some(known => JSON.stringify(canonical(known)) === candidate)
}
function migrateGlmExamplePreferences(value) {
  const next = structuredClone(value)
  if (Array.isArray(next.visible) && next.visible.includes('glm-json') && !next.visible.includes('glm')) next.visible.push('glm')
  if (Array.isArray(next.visible)) next.visible = next.visible.filter(id => id !== 'glm-json')
  if (Array.isArray(next.order)) next.order = next.order.filter(id => id !== 'glm-json')
  if (next.collapsed) delete next.collapsed['glm-json']
  return next
}
function mapProviderResponse(config, payload) {
  if (config !== glmConfig) return mapResponse(config, payload)
  if (!payload?.success) throw new Error('接口报告查询失败')
  return parseGlmPayload(payload)
}
async function loadGlmCredential({ env, readStored, readFile, projectDir }) {
  const fromEnv = typeof env?.GLM_API_KEY === 'string' ? env.GLM_API_KEY.trim() : ''
  if (fromEnv) return { key: fromEnv, source: '环境变量 GLM_API_KEY' }
  const stored = await readStored()
  if (stored) return { key: stored, source: '本机加密保存的 API Key' }
  try {
    const text = await readFile(path.join(projectDir, '.env'))
    let value = ''
    for (const line of String(text).split(/\r?\n/)) {
      const trimmed = line.trim()
      if (!trimmed || trimmed.startsWith('#')) continue
      const index = trimmed.indexOf('=')
      if (index >= 0 && trimmed.slice(0, index).trim() === 'GLM_API_KEY') {
        value = trimmed.slice(index + 1).trim()
      }
    }
    if (value) return { key: value, source: '项目 .env' }
  } catch { /* Missing project environment file is normal. */ }
  return { key: '', source: '' }
}
module.exports = { glmConfig, mapProviderResponse, isUnmodifiedGlmExample, migrateGlmExamplePreferences, loadGlmCredential }
