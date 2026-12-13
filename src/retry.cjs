'use strict'

const { setTimeout: sleep } = require('node:timers/promises')

function transient(message) {
  return Object.assign(new Error(message), { retryable: true })
}

function httpError(status, message, retryAfter) {
  let retryAt = 0
  if (status === 429 && typeof retryAfter === 'string') {
    const raw = retryAfter.trim()
    const at = /^\d+$/.test(raw) ? Date.now() + Number(raw) * 1000
      : raw.endsWith('GMT') ? Date.parse(raw) : NaN
    if (Number.isSafeInteger(at) && at > Date.now()) retryAt = at
  }
  return Object.assign(new Error(message), {
    retryAt,
    retryable: [408, 500, 502, 503, 504].includes(status),
    unauthorized: status === 401 || status === 403
  })
}

async function withRetries(request, options = {}) {
  if (options.cooldown?.until > Date.now()) throw new Error('请求受限（HTTP 429），等待服务恢复')
  const attempts = Math.min(3, Math.max(1, Math.floor(Number(options.attempts) || 3)))
  for (let i = 1; ; i++) {
    try {
      return await request()
    } catch (error) {
      if (error.retryAt && options.cooldown) options.cooldown.until = error.retryAt
      if (!error.retryable || i >= attempts || options.signal?.aborted) throw error
      if (options.sleep) await options.sleep(2000 * i)
      else await sleep(2000 * i, undefined, { signal: options.signal })
    }
  }
}

module.exports = { transient, httpError, withRetries }
