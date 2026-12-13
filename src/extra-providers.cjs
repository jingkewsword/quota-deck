'use strict'

// Declarative providers deliberately support one HTTPS GET and no executable expressions.
const dns = require('node:dns/promises')
const https = require('node:https')
const net = require('node:net')
const { transient, httpError } = require('./retry.cjs')

const MAX_RESPONSE = 1024 * 1024
const MAX_CONFIG = 128 * 1024
const UNITS = { ms: 1, seconds: 1000, minutes: 60000, hours: 3600000, days: 86400000 }
const IDENT = /^[a-z][a-z0-9-]{0,39}$/
const ENV = /^[A-Z][A-Z0-9_]{0,127}$/

function fail(where, message) { throw new Error(`${where}: ${message}`) }
function object(value, where, allowed, required = []) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) fail(where, '需要对象')
  // Unknown keys can themselves contain pasted secrets; do not echo them.
  for (const key of Object.keys(value)) if (!allowed.includes(key)) fail(where, '包含不支持的字段，请核对格式且不要在 JSON 中填写凭据')
  for (const key of required) if (!Object.hasOwn(value, key)) fail(`${where}.${key}`, '必填')
}
function string(value, where, max = 120) {
  if (typeof value !== 'string' || !value.trim() || value.trim() !== value || value.length > max || /[\u0000-\u001f\u007f]/u.test(value)) fail(where, '需要非空文本')
}
function safeUrl(value, where) {
  string(value, where, 2048)
  let url
  try { url = new URL(value) } catch { fail(where, '需要有效的 HTTPS 地址') }
  const authority = value.slice(8).split(/[/?#]/, 1)[0]
  if (!value.startsWith('https://') || /[:@]/.test(authority) || /[?#]/.test(value) || url.protocol !== 'https:' || url.username || url.password || url.port || url.search || url.hash || net.isIP(url.hostname) || !url.hostname.includes('.') || !/^[a-z0-9.-]+$/.test(url.hostname) || url.hostname.endsWith('.'))
    fail(where, '只允许无账号、端口、参数和片段的 HTTPS 域名地址')
  return url
}
function field(value, where) {
  object(value, where, ['path', 'unit', 'legacyNumber', 'optional'], ['path', 'unit'])
  for (const name of ['legacyNumber', 'optional']) if (value[name] !== undefined && typeof value[name] !== 'boolean') fail(`${where}.${name}`, '需要布尔值')
  if (!Array.isArray(value.path) || !value.path.length || value.path.length > 16) fail(`${where}.path`, '需要 1 至 16 段路径')
  for (const part of value.path) {
    if (typeof part === 'string' && /^[A-Za-z_][A-Za-z0-9_-]{0,79}$/.test(part) && !['__proto__', 'constructor', 'prototype'].includes(part)) continue
    if (Number.isInteger(part) && part >= 0 && part <= 1000) continue
    object(part, `${where}.path`, ['field', 'equals', 'first'], ['field', 'equals'])
    if (part.first !== undefined && typeof part.first !== 'boolean') fail(`${where}.path`, 'first 需要布尔值')
    if (typeof part.field !== 'string' || !/^[A-Za-z_][A-Za-z0-9_-]{0,79}$/.test(part.field) || ['__proto__', 'constructor', 'prototype'].includes(part.field)) fail(`${where}.path`, '筛选字段无效')
    string(part.equals, `${where}.path.equals`, 80)
  }
}
function validateConfig(config) {
  object(config, '配置', ['id', 'name', 'visible', 'website', 'auth', 'request', 'success', 'slots', 'plan', 'details', 'display'], ['id', 'name', 'auth', 'request', 'slots'])
  if (typeof config.id !== 'string' || !IDENT.test(config.id) || ['glm', 'codex', 'constructor'].includes(config.id)) fail('id', '需要小写字母开头的唯一 ID，不能使用保留 ID')
  string(config.name, 'name', 60)
  if (config.visible !== undefined && typeof config.visible !== 'boolean') fail('visible', '需要布尔值')
  if (config.website !== undefined) safeUrl(config.website, 'website')
  object(config.auth, 'auth', ['env', 'header', 'prefix'], ['env', 'header'])
  if (typeof config.auth.env !== 'string' || !ENV.test(config.auth.env)) fail('auth.env', '需要大写环境变量名')
  if (config.auth.header !== 'Authorization' && config.auth.header !== 'X-API-Key') fail('auth.header', '只支持 Authorization 或 X-API-Key')
  if (config.auth.prefix !== undefined && !['', 'Bearer '].includes(config.auth.prefix)) fail('auth.prefix', '只支持空文本或 Bearer 空格')
  object(config.request, 'request', ['url', 'allowPrivate'], ['url'])
  if (config.request.allowPrivate !== undefined && typeof config.request.allowPrivate !== 'boolean') fail('request.allowPrivate', '需要布尔值')
  safeUrl(config.request.url, 'request.url')
  if (config.success !== undefined) {
    object(config.success, 'success', ['path', 'equals', 'truthy'], ['path', 'equals'])
    if (config.success.truthy !== undefined && typeof config.success.truthy !== 'boolean') fail('success.truthy', '需要布尔值')
    field({ path: config.success.path, unit: 'value' }, 'success')
    if (!['boolean', 'string', 'number'].includes(typeof config.success.equals) || (typeof config.success.equals === 'number' && !Number.isFinite(config.success.equals)) || (typeof config.success.equals === 'string' && config.success.equals.length > 80)) fail('success.equals', '需要简短的布尔值、数字或文本')
  }
  if (config.display !== undefined) {
    object(config.display, 'display', ['daily', 'balance', 'rate'])
    for (const key of ['daily', 'balance', 'rate']) if (config.display[key] !== undefined && typeof config.display[key] !== 'boolean') fail(`display.${key}`, '需要布尔值')
  }
  if (config.plan !== undefined) {
    object(config.plan, 'plan', ['path'], ['path'])
    field({ path: config.plan.path, unit: 'value' }, 'plan')
  }
  if (config.details !== undefined) {
    object(config.details, 'details', ['path', 'typeField', 'exclude', 'labels', 'currentField', 'totalField', 'remainingField'], ['path', 'typeField', 'exclude', 'labels', 'currentField', 'totalField', 'remainingField'])
    field({ path: config.details.path, unit: 'value' }, 'details')
    const validField = value => typeof value === 'string' && /^[A-Za-z_][A-Za-z0-9_-]{0,79}$/.test(value) && !['__proto__', 'constructor', 'prototype'].includes(value)
    for (const name of ['typeField', 'currentField', 'totalField', 'remainingField']) if (!validField(config.details[name])) fail(`details.${name}`, '字段名无效')
    if (!Array.isArray(config.details.exclude) || config.details.exclude.length > 20 || config.details.exclude.some(value => typeof value !== 'string' || value.length > 80)) fail('details.exclude', '需要类型名称数组')
    object(config.details.labels, 'details.labels', Object.keys(config.details.labels || {}))
    if (Object.keys(config.details.labels).length > 20) fail('details.labels', '标签过多')
    for (const [key, label] of Object.entries(config.details.labels)) { if (!validField(key)) fail('details.labels', '类型名称无效'); string(label, 'details.labels', 60) }
  }
  if (!Array.isArray(config.slots) || config.slots.length < 1 || config.slots.length > 3) fail('slots', '需要 1 至 3 个用量窗口')
  const seen = new Set()
  for (const [index, slot] of config.slots.entries()) {
    const where = `slots[${index}]`
    object(slot, where, ['id', 'label', 'used', 'limit', 'reset', 'period', 'optional'], ['id', 'label', 'used'])
    if (!['primary', 'weekly', 'monthly'].includes(slot.id) || (index === 0 && slot.id !== 'primary') || (index > 0 && slot.id === 'primary') || seen.has(slot.id)) fail(`${where}.id`, '首项必须是 primary，其他项只能是唯一的 weekly 或 monthly')
    seen.add(slot.id)
    if (slot.optional !== undefined && typeof slot.optional !== 'boolean') fail(`${where}.optional`, '需要布尔值')
    string(slot.label, `${where}.label`, 40)
    field(slot.used, `${where}.used`)
    if (!['percent', 'count', 'bytes', 'kilobytes', 'megabytes', 'gigabytes'].includes(slot.used.unit)) fail(`${where}.used.unit`, '不支持的用量单位')
    if (slot.used.unit !== 'percent' && slot.limit === undefined) fail(`${where}.limit`, '非百分比用量需要上限')
    if (slot.used.unit === 'percent' && slot.limit !== undefined) fail(`${where}.limit`, '百分比用量不能设置上限')
    if (slot.limit !== undefined) { field(slot.limit, `${where}.limit`); if (!['count', 'bytes', 'kilobytes', 'megabytes', 'gigabytes'].includes(slot.limit.unit)) fail(`${where}.limit.unit`, '不支持的上限单位') }
    if (slot.reset !== undefined) { field(slot.reset, `${where}.reset`); if (!['unix-seconds', 'unix-ms', 'unix-auto', 'iso', 'in-seconds', 'in-ms'].includes(slot.reset.unit)) fail(`${where}.reset.unit`, '不支持的重置时间单位') }
    if (slot.period !== undefined) { object(slot.period, `${where}.period`, ['value', 'unit'], ['value', 'unit']); if (!Number.isFinite(slot.period.value) || slot.period.value <= 0 || !Object.hasOwn(UNITS, slot.period.unit) || slot.period.value * UNITS[slot.period.unit] > 366 * UNITS.days) fail(`${where}.period`, '周期无效或超过 366 天') }
  }
  return config
}
function getPath(value, segments, where) {
  for (const part of segments) {
    if (part && typeof part === 'object') {
      if (!Array.isArray(value)) fail(where, '筛选目标不是数组')
      const matches = value.filter(item => item && typeof item === 'object' && Object.hasOwn(item, part.field) && item[part.field] === part.equals)
      if (matches.length === 0) { const error = new Error(`${where}: 筛选没有匹配项`); error.code = 'NO_MATCH'; throw error }
      if (matches.length > 1 && part.first !== true) fail(where, '筛选必须恰好匹配一项')
      value = matches[0]
    } else {
      if (!value || typeof value !== 'object' || !Object.hasOwn(value, part)) fail(where, '响应缺少路径')
      value = value[part]
    }
  }
  return value
}
function numeric(value, where) {
  if (typeof value !== 'number' || !Number.isFinite(value) || value < 0) fail(where, '需要非负数字')
  return value
}
function mapResponse(config, payload, now = Date.now()) {
  validateConfig(config)
  if (config.success) {
    let value
    try { value = getPath(payload, config.success.path, 'success') } catch { throw new Error('接口报告查询失败') }
    if (config.success.truthy ? !value : value !== config.success.equals) throw new Error('接口报告查询失败')
  }
  const scale = { count: 1, bytes: 1, kilobytes: 1000, megabytes: 1e6, gigabytes: 1e9 }
  const windows = config.slots.map((slot, i) => {
    const where = `slots[${i}]`
    let usedRaw
    try { usedRaw = getPath(payload, slot.used.path, `${where}.used`) } catch (error) {
      if (!slot.optional) throw error
      try { getPath(payload, slot.used.path.slice(0, -1), `${where}.used`) } catch (parentError) {
        if (parentError.code === 'NO_MATCH' || (parentError.message.includes('响应缺少路径') || parentError.message.includes('筛选目标不是数组'))) return null
        throw parentError
      }
      if (!slot.used.optional) throw error
    }
    let used
    if (slot.used.legacyNumber) { used = Number(usedRaw); if (!Number.isFinite(used)) used = 0 }
    else used = numeric(usedRaw, `${where}.used`)
    if (slot.limit) {
      const limit = numeric(getPath(payload, slot.limit.path, `${where}.limit`), `${where}.limit`)
      if (!limit || ((slot.used.unit === 'count') !== (slot.limit.unit === 'count'))) fail(`${where}.limit`, '上限必须大于零且与用量单位兼容')
      used = used * scale[slot.used.unit] / (limit * scale[slot.limit.unit]) * 100
    }
    if (!Number.isFinite(used)) fail(`${where}.used`, '百分比超出范围')
    let resetAt = null
    if (slot.reset) {
      let raw
      try { raw = getPath(payload, slot.reset.path, `${where}.reset`) } catch (error) { if (!slot.reset.optional) throw error }
      if (slot.reset.legacyNumber) {
        const number = Number(raw)
        resetAt = Number.isFinite(number) && number > 0 ? (number > 1e12 ? number : number * 1000) : null
      } else if (slot.reset.unit === 'iso') {
        if (typeof raw !== 'string' || !/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d{1,3})?(?:Z|[+-]\d\d:\d\d)$/.test(raw)) fail(`${where}.reset`, '需要带时区的 ISO 时间')
        resetAt = Date.parse(raw)
      } else {
        const number = numeric(raw, `${where}.reset`)
        resetAt = slot.reset.unit === 'unix-seconds' ? number * 1000 : slot.reset.unit === 'unix-ms' ? number : slot.reset.unit === 'unix-auto' ? (number > 1e12 ? number : number * 1000) : now + number * (slot.reset.unit === 'in-seconds' ? 1000 : 1)
      }
      if (!slot.reset.legacyNumber && (!Number.isFinite(resetAt) || resetAt <= 0 || resetAt > 8.64e15)) fail(`${where}.reset`, '重置时间无效')
    }
    return { id: slot.id, label: slot.label, usedPercent: Math.min(100, Math.max(0, used)), resetAt, periodMs: slot.period ? slot.period.value * UNITS[slot.period.unit] : null }
  }).filter(Boolean)
  const result = { windows }
  if (config.plan) {
    try {
      const plan = getPath(payload, config.plan.path, 'plan')
      if (typeof plan === 'string' && plan.length <= 120) result.planType = plan
    } catch { /* Optional display fields do not fail the primary quota. */ }
  }
  if (config.details) {
    try {
      const spec = config.details
      const items = getPath(payload, spec.path, 'details')
      if (Array.isArray(items)) result.details = items.filter(item => item && typeof item === 'object' && !spec.exclude.includes(item[spec.typeField])).map(item => {
        const type = String(item[spec.typeField] || '').slice(0, 80)
        const number = key => { const value = Number(item[key]); return Number.isFinite(value) ? value : 0 }
        return { type, label: Object.hasOwn(spec.labels, type) ? spec.labels[type] : (type || '其他配额'), current: number(spec.currentField), total: number(spec.totalField), remaining: number(spec.remainingField) }
      })
    } catch { /* Details are optional. */ }
  }
  return result
}

// IPv4 only. Reject non-public, reserved, documentation, multicast and transition ranges.
function publicV4(address) {
  if (net.isIP(address) !== 4) return false
  const [a, b, c] = address.split('.').map(Number)
  return !(a === 0 || a === 10 || a === 127 || a >= 224 || (a === 100 && b >= 64 && b <= 127) || (a === 169 && b === 254) || (a === 172 && b >= 16 && b <= 31) || (a === 192 && (b === 168 || b === 0 || (b === 88 && c === 99) || (b === 2 && c === 0))) || (a === 198 && (b === 18 || b === 19 || (b === 51 && c === 100))) || (a === 203 && b === 0 && c === 113))
}
// Only RFC 1918 unicast can be approved; other reserved ranges remain blocked.
function privateV4(address) {
  if (net.isIP(address) !== 4) return false
  const [a, b] = address.split('.').map(Number)
  return a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168)
}
async function resolveAddresses(config, options = {}) {
  const url = safeUrl(config.request.url, 'request.url')
  const signal = options.signal
  if (signal?.aborted) throw new Error('授权已撤销')
  let addresses
  let timer
  let onAbort
  try {
    addresses = await Promise.race([
      (options.resolve4 || dns.resolve4)(url.hostname),
      new Promise((_, reject) => { timer = setTimeout(() => reject(new Error('timeout')), 15000); timer.unref() }),
      ...(signal ? [new Promise((_, reject) => {
        onAbort = () => reject(new Error('cancelled'))
        signal.addEventListener('abort', onAbort, { once: true })
        if (signal.aborted) onAbort()
      })] : [])
    ])
  } catch {
    if (signal?.aborted) throw new Error('授权已撤销')
    throw transient('域名解析失败或超时')
  } finally {
    clearTimeout(timer)
    if (onAbort) signal.removeEventListener('abort', onAbort)
  }
  if (signal?.aborted) throw new Error('授权已撤销')
  if (Array.isArray(addresses) && addresses.every(address => typeof address === 'string') && Array.isArray(options.approvedAddresses)) {
    const observed = [...new Set(addresses)].sort()
    if (observed.length !== options.approvedAddresses.length || observed.some((address, i) => address !== options.approvedAddresses[i])) {
      throw Object.assign(new Error('域名解析地址已变化，请检查后选择测试连接'), { code: 'EXTRA_DNS_CHANGED' })
    }
  }
  const allowPrivate = config.request.allowPrivate !== false && (config.request.allowPrivate === true || options.allowPrivateForApproval === true)
  if (!Array.isArray(addresses) || !addresses.length || addresses.some(address => !publicV4(address) && !(allowPrivate && privateV4(address)))) throw new Error('域名解析结果包含不支持或未允许的非公网地址')
  return [...new Set(addresses)].sort()
}
async function requestJson(config, credential, options = {}) {
  validateConfig(config)
  if (typeof credential !== 'string' || !/^[\x21-\x7e]{1,4096}$/.test(credential)) throw new Error('API Key 缺失或含有非法字符')
  const url = safeUrl(config.request.url, 'request.url')
  const signal = options.signal
  const addresses = await resolveAddresses(config, { ...options, allowPrivateForApproval: Array.isArray(options.approvedAddresses) && options.allowPreviouslyApprovedPrivate === true })
  if (addresses.some(privateV4) && !options.approvedAddresses) throw new Error('内网地址需要先建立网络绑定')
  const request = options.request || https.request
  return await new Promise((resolve, reject) => {
    let done = false
    const finish = (error, value) => { if (!done) { done = true; error ? reject(error) : resolve(value) } }
    const timeoutSignal = AbortSignal.timeout(15000)
    const req = request(url, { method: 'GET', headers: { Accept: 'application/json', [config.auth.header]: `${config.auth.prefix || ''}${credential}` }, lookup: (_host, _options, callback) => callback(null, addresses[0], 4), family: 4, signal: signal ? AbortSignal.any([signal, timeoutSignal]) : timeoutSignal, agent: false }, response => {
      if (response.statusCode < 200 || response.statusCode >= 300) {
        response.destroy()
        finish(httpError(response.statusCode, `请求失败（HTTP ${response.statusCode}）`, response.headers?.['retry-after']))
        return
      }
      if (Number(response.headers['content-length']) > MAX_RESPONSE || (response.headers['content-encoding'] && response.headers['content-encoding'] !== 'identity')) { response.destroy(); finish(new Error('响应过大或使用了不支持的压缩')); return }
      const chunks = []; let size = 0
      response.on('data', chunk => { size += chunk.length; if (size > MAX_RESPONSE) { response.destroy(); finish(new Error('响应超过 1 MiB')); return } chunks.push(chunk) })
      response.on('error', () => finish(transient('响应读取失败')))
      response.on('aborted', () => finish(transient('响应读取失败')))
      response.on('end', () => { try { finish(null, JSON.parse(Buffer.concat(chunks).toString('utf8'))) } catch { finish(new Error('响应不是有效 JSON')) } })
    })
    req.on('timeout', () => { req.destroy(); finish(transient('请求超时')) })
    req.on('error', () => finish(signal?.aborted ? new Error('授权已撤销') : transient('网络请求失败')))
    if (signal?.aborted) { req.destroy(); finish(new Error('授权已撤销')); return }
    req.end()
  })
}

async function connectExtra(config, credential, confirm, transport = requestJson, options = {}) {
  validateConfig(config)
  if (typeof credential !== 'string' || !/^[\x21-\x7e]{1,4096}$/.test(credential)) throw new Error('API Key 缺失或含有非法字符')
  if (options.signal?.aborted) throw new Error('授权已撤销')
  const addresses = await resolveAddresses(config, { ...options, allowPrivateForApproval: true })
  if (!(await confirm({ domain: new URL(config.request.url).hostname, header: config.auth.header, addresses }))) return null
  if (options.signal?.aborted) throw new Error('授权已撤销')
  const payload = await transport(config, credential, { ...options, approvedAddresses: addresses, allowPreviouslyApprovedPrivate: true })
  if (options.signal?.aborted) throw new Error('授权已撤销')
  return mapResponse(config, payload)
}

module.exports = { MAX_CONFIG, MAX_RESPONSE, validateConfig, mapResponse, requestJson, connectExtra, publicV4, privateV4, resolveAddresses }
