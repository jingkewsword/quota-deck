'use strict'

// GLM Coding Plan + OpenAI Codex 配额数据层。
// 接口、认证来源、重试与“沿用上次成功数据”的语义移植自
// projects/glm-quota-monitor/dual-quota.py，保持两边行为一致。

const path = require('node:path')
const { transient, httpError, withRetries } = require('./retry.cjs')

const GLM_URL = 'https://open.bigmodel.cn/api/monitor/usage/quota/limit'
const CODEX_URL = 'https://chatgpt.com/backend-api/wham/usage'
const CODEX_RESET_CREDITS_URL = 'https://chatgpt.com/backend-api/wham/rate-limit-reset-credits'
const DEFAULT_TIMEOUT_MS = 15000
const DEFAULT_ATTEMPTS = 3

const HOUR_MS = 3600 * 1000
const DAY_MS = 24 * HOUR_MS
// 时间进度预估层的窗口时长：GLM / Codex 5h 窗口，周窗口 7 天。
const FIVE_HOUR_MS = 5 * HOUR_MS
const WEEKLY_MS = 7 * DAY_MS

function toEpochMs(value) {
  const numeric = Number(value)
  if (!Number.isFinite(numeric) || numeric <= 0) return null
  // GLM 的 nextResetTime 是毫秒，Codex 的 reset_at 是秒；
  // 用 2001 年之后才可能出现的毫秒量级（>1e12）区分两种单位。
  return numeric > 1e12 ? numeric : numeric * 1000
}

function clampPercent(value) {
  const numeric = Number(value)
  if (!Number.isFinite(numeric)) return 0
  return Math.min(100, Math.max(0, numeric))
}

function optionalCount(value) {
  const numeric = Number(value)
  return Number.isFinite(numeric) ? numeric : null
}

function errorMessage(error) {
  const text = error instanceof Error ? error.message : String(error ?? '未知错误')
  return text.length > 200 ? `${text.slice(0, 200)}…` : text
}

// --- 认证加载 ---------------------------------------------------------------

function parseEnvText(text) {
  const result = {}
  for (const line of String(text).split(/\r?\n/)) {
    const trimmed = line.trim()
    if (!trimmed || trimmed.startsWith('#')) continue
    const at = trimmed.indexOf('=')
    if (at <= 0) continue
    result[trimmed.slice(0, at).trim()] = trimmed.slice(at + 1).trim()
  }
  return result
}

async function readJson(ctx, file) {
  return JSON.parse(await ctx.readFile(file, 'utf8'))
}

async function loadGlmKey(ctx) {
  const fromEnv = typeof ctx.env?.GLM_API_KEY === 'string' ? ctx.env.GLM_API_KEY.trim() : ''
  if (fromEnv) return fromEnv
  const fromApp = await ctx.readStoredGlmKey?.()
  if (fromApp) return fromApp
  try {
    const envFile = parseEnvText(await ctx.readFile(path.join(ctx.projectDir, '.env'), 'utf8'))
    const fromFile = typeof envFile.GLM_API_KEY === 'string' ? envFile.GLM_API_KEY.trim() : ''
    if (fromFile) return fromFile
  } catch {
    // .env 缺失不是错误：继续回退到下一个来源。
  }
  throw new Error('请在右键菜单配置 API Key')
}

const CODEX_AUTH_CLAIM = 'https://api.openai.com/auth'

// 与 Codex 本地认证记录使用的身份声明一致；这些声明仅用于本机数据隔离，
// 并非 JWT 签名验证或访问控制。
function jwtClaims(token) {
  if (typeof token !== 'string' || token.length > 65536) return null
  const parts = token.split('.')
  if (parts.length !== 3 || parts.some(part => !/^[A-Za-z0-9_-]+$/.test(part))) return null
  try {
    const payload = Buffer.from(parts[1], 'base64url')
    if (payload.toString('base64url') !== parts[1]) return null
    const claims = JSON.parse(payload.toString('utf8'))
    return claims && typeof claims === 'object' && !Array.isArray(claims) ? claims : null
  } catch {
    return null
  }
}

function validIdentityPart(value) {
  return typeof value === 'string' && value.length > 0 && value.length <= 256 &&
    value.trim() === value && !/[\s\u0000-\u001f\u007f]/u.test(value)
}

function codexHistoryIdentity(tokens, accountId) {
  const claims = jwtClaims(tokens?.id_token)
  const auth = claims?.[CODEX_AUTH_CLAIM]
  if (!auth || typeof auth !== 'object' || Array.isArray(auth)) return null
  const user = auth.chatgpt_user_id ?? auth.user_id
  if (!validIdentityPart(accountId) || !validIdentityPart(user) ||
      (auth.chatgpt_account_id != null && !validIdentityPart(auth.chatgpt_account_id))) return null
  // 工作区切换只更新 access token；ID token 可能仍属于切换前的工作区。
  const accessClaims = jwtClaims(tokens?.access_token)
  if (typeof tokens?.access_token === 'string' && tokens.access_token.split('.').length === 3 && !accessClaims)
    return null
  let matchedUser = false
  let accessWorkspace
  if (accessClaims && Object.hasOwn(accessClaims, CODEX_AUTH_CLAIM)) {
    const accessAuth = accessClaims[CODEX_AUTH_CLAIM]
    if (!accessAuth || typeof accessAuth !== 'object' || Array.isArray(accessAuth)) return null
    for (const field of ['chatgpt_user_id', 'user_id']) {
      const value = accessAuth[field]
      if (value == null) continue
      if (!validIdentityPart(value)) return null
      if (auth[field] != null) {
        if (!validIdentityPart(auth[field]) || value !== auth[field]) return null
      }
    }
    // Codex 将 chatgpt_user_id 缺失时的 user_id 作为同一成员标识的回退。
    const accessUser = accessAuth.chatgpt_user_id ?? accessAuth.user_id
    if (accessUser != null && accessUser !== user) return null
    matchedUser = accessUser != null
    accessWorkspace = accessAuth.chatgpt_account_id
    if (accessWorkspace != null && accessWorkspace !== accountId) return null
  }
  if (auth.chatgpt_account_id !== accountId && (accessWorkspace !== accountId || !matchedUser)) return null
  return { workspaceId: accountId, userId: user }
}

async function loadCodexAuth(ctx) {
  let tokens
  try {
    const override = ctx.env?.QUOTA_DECK_HOME_DIR
    const directory = override ? path.join(override, '.codex') : ctx.env?.CODEX_HOME || path.join(ctx.home, '.codex')
    tokens = (await readJson(ctx, path.join(directory, 'auth.json'))).tokens
  } catch {
    throw new Error('未找到 Codex 登录信息，请先 codex login')
  }
  const accessToken = typeof tokens?.access_token === 'string' ? tokens.access_token.trim() : ''
  const accountId = typeof tokens?.account_id === 'string' ? tokens.account_id.trim() : ''
  if (!accessToken || !accountId) throw new Error('Codex 认证信息不完整，请重新登录')
  return { accessToken, accountId, historyIdentity: codexHistoryIdentity(tokens, accountId) }
}

// --- 抓取与解析 -------------------------------------------------------------

async function fetchJson(ctx, url, headers) {
  let response
  try {
    response = await ctx.fetch(url, {
      headers,
      redirect: 'error',
      signal: ctx.timeoutMs ? AbortSignal.timeout(ctx.timeoutMs) : undefined
    })
  } catch (error) {
    if (error && (error.name === 'TimeoutError' || error.name === 'AbortError'))
      throw transient('请求超时')
    throw transient('网络请求失败')
  }
  if (!response.ok) {
    if (response.status === 401) throw httpError(401, '认证失败（HTTP 401）')
    if (response.status === 403) throw httpError(403, '访问被拒绝（HTTP 403），请检查账号权限或网络环境')
    throw httpError(response.status, `HTTP ${response.status}`, response.headers?.get?.('retry-after'))
  }
  try {
    return await response.json()
  } catch {
    throw new Error('响应不是有效 JSON')
  }
}

// 维护者确认的展示映射：GLM 的 TIME_LIMIT 显示为「MCP 余额」。
function glmLimitLabel(type) {
  if (type === 'TIME_LIMIT') return 'MCP 余额'
  if (type === 'MCP_LIMIT') return 'MCP 调用配额'
  return type || '其他配额'
}

function parseGlmPayload(payload) {
  if (!payload || typeof payload !== 'object') throw new Error('响应格式异常')
  if (!payload.success) throw new Error('GLM 接口拒绝了查询')
  const data = payload.data || {}
  const limits = Array.isArray(data.limits) ? data.limits : []
  const tokenLimit =
    limits.find((limit) => limit && typeof limit === 'object' && limit.type === 'TOKENS_LIMIT') ||
    null
  const others = limits.filter(
    (limit) => limit && typeof limit === 'object' && limit.type !== 'TOKENS_LIMIT'
  )
  return {
    level: typeof data.level === 'string' ? data.level : '',
    tokenWindow: tokenLimit
      ? {
          usedPercent: clampPercent(tokenLimit.percentage),
          resetAt: toEpochMs(tokenLimit.nextResetTime),
          periodMs: FIVE_HOUR_MS
        }
      : null,
    others: others.map((limit) => ({
      type: String(limit.type || ''),
      label: glmLimitLabel(String(limit.type || '')),
      total: optionalCount(limit.usage) ?? 0,
      current: optionalCount(limit.currentValue) ?? 0,
      remaining: optionalCount(limit.remaining) ?? 0
    }))
  }
}

const CODEX_WINDOW_IDS = ['primary_window', 'secondary_window']

function codexWindowLabel(id, planType, periodMs) {
  if (periodMs === null) return '配额窗口'
  if (periodMs === WEEKLY_MS) return id === 'primary_window' && planType === 'prolite' ? '每周' : '周窗口'
  if (periodMs % DAY_MS === 0) return `${periodMs / DAY_MS}天窗口`
  if (periodMs % HOUR_MS === 0) return `${periodMs / HOUR_MS}h 窗口`
  if (periodMs % 60000 === 0) return `${periodMs / 60000}分钟窗口`
  return `${periodMs / 1000}秒窗口`
}

function codexPeriodMs(window, id, planType) {
  const seconds = window.limit_window_seconds
  if (seconds != null) {
    if (!Number.isSafeInteger(seconds) || seconds <= 0 || seconds > WEEKLY_MS / 1000) return null
    return seconds * 1000
  }
  // 老响应不含时长时维持现有映射；显式非法值不猜测窗口长度。
  if (id === 'secondary_window') return WEEKLY_MS
  return planType === 'prolite' ? WEEKLY_MS : FIVE_HOUR_MS
}

function parseCodexPayload(payload) {
  const rateLimit = payload?.rate_limit
  if (!rateLimit || typeof rateLimit !== 'object') throw new Error('未获取到配额数据')
  const planType = typeof payload?.plan_type === 'string' ? payload.plan_type : ''
  const windows = []
  for (const id of CODEX_WINDOW_IDS) {
    const window = rateLimit[id]
    if (!window || typeof window !== 'object') continue
    const periodMs = codexPeriodMs(window, id, planType)
    windows.push({
      id,
      label: codexWindowLabel(id, planType, periodMs),
      usedPercent: clampPercent(window.used_percent),
      resetAt: toEpochMs(window.reset_at),
      periodMs
    })
  }
  const credits = payload?.rate_limit_reset_credits?.available_count
  return {
    planType,
    windows,
    credits: optionalCount(credits)
  }
}

async function fetchGlmQuota(ctx) {
  const key = await loadGlmKey(ctx)
  const payload = await fetchJson(ctx, GLM_URL, {
    Authorization: key,
    'Accept-Language': 'en-US,en'
  })
  return parseGlmPayload(payload)
}

async function notifyCodexAccount(ctx, accountId) {
  try {
    await ctx.onCodexAccount?.(accountId)
  } catch {
    // 不让回调异常将账号或其他私有数据带进供应商错误。
    throw new Error('无法安全隔离 Codex 历史')
  }
}

async function fetchCodexQuota(ctx) {
  let auth
  try {
    auth = await loadCodexAuth(ctx)
  } catch (error) {
    await notifyCodexAccount(ctx, null)
    throw error
  }
  const { accessToken, accountId, historyIdentity } = auth
  await notifyCodexAccount(ctx, historyIdentity)
  const headers = {
    Authorization: `Bearer ${accessToken}`,
    'ChatGPT-Account-Id': accountId,
    Accept: 'application/json',
    'User-Agent': 'Mozilla/5.0',
    Origin: 'https://chatgpt.com',
    Referer: 'https://chatgpt.com/'
  }
  // Keep the comparison in the main process. For an unknown member, only
  // the exact same login can authorize a live (never persisted) result.
  const stillCurrent = async () => {
    const latest = await loadCodexAuth(ctx).catch(() => null)
    if (!latest || latest.accountId !== accountId) return false
    if (!historyIdentity) return !latest.historyIdentity && latest.accessToken === accessToken
    return latest.historyIdentity?.workspaceId === historyIdentity.workspaceId &&
      latest.historyIdentity.userId === historyIdentity.userId
  }
  let data
  try {
    data = await requestCodex(ctx, headers, stillCurrent)
  } catch (error) {
    if (error.unauthorized || !(await stillCurrent())) {
      await notifyCodexAccount(ctx, null)
      if (!error.unauthorized) throw new Error('Codex 登录信息已变化，请刷新')
    }
    throw error
  }
  if (!(await stillCurrent())) {
    await notifyCodexAccount(ctx, null)
    throw new Error('Codex 登录信息已变化，请刷新')
  }
  ctx.onCodexVerified?.(stillCurrent)
  return data
}

async function requestCodex(ctx, headers, stillCurrent) {
  // Check after account activation so a cooldown cannot keep a switched
  // account's data visible. The outer provider loop owns transient retries.
  const data = parseCodexPayload(await withRetries(() => fetchJson(ctx, CODEX_URL, headers),
    { attempts: 1, cooldown: ctx.codexCooldown }))
  if (data.credits > 0) {
    if (!(await stillCurrent())) throw new Error('Codex 登录信息已变化，请刷新')
    try {
      const details = await fetchJson(
        { ...ctx, timeoutMs: Math.min(ctx.timeoutMs ?? 3000, 3000) },
        CODEX_RESET_CREDITS_URL,
        headers
      )
      if (Array.isArray(details?.credits)) {
        data.creditExpiries = details.credits
          .filter((credit) => credit?.status === 'available')
          .map(({ expires_at: expiry }) => {
            const timestamp = typeof expiry === 'string' && expiry.includes('T')
              ? Date.parse(expiry)
              : toEpochMs(expiry)
            return Number.isFinite(timestamp) && timestamp > 0 && timestamp <= 8.64e15
              ? timestamp
              : null
          })
      }
    } catch {
      // 明细是可选信息；不覆盖已有券数，也不让用量查询失败。
    }
  }
  return data
}

async function runProvider(ctx, fetchOne) {
  try {
    const data = await withRetries(() => fetchOne(ctx), ctx)
    return { data, dataAt: Date.now(), error: null }
  } catch (error) {
    return { data: null, error: errorMessage(error) }
  }
}

// 并行抓取各家配额；每家独立重试，失败不影响其他家。
async function fetchQuota(ctx) {
  const [glm, codex] = await Promise.all([
    ctx.skipGlm ? Promise.resolve(null) : runProvider(ctx, fetchGlmQuota),
    runProvider(ctx, fetchCodexQuota)
  ])
  return { glm, codex }
}

module.exports = {
  GLM_URL,
  CODEX_URL,
  CODEX_RESET_CREDITS_URL,
  FIVE_HOUR_MS,
  WEEKLY_MS,
  DEFAULT_TIMEOUT_MS,
  DEFAULT_ATTEMPTS,
  toEpochMs,
  clampPercent,
  parseGlmPayload,
  parseCodexPayload,
  fetchGlmQuota,
  fetchCodexQuota,
  codexHistoryIdentity,
  codexWindowLabel,
  readHistoryIdentity: async ctx => (await loadCodexAuth(ctx)).historyIdentity,
  fetchQuota
}
