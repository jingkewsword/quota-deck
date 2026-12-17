'use strict'

const test = require('node:test')
const assert = require('node:assert/strict')
const path = require('node:path')
const { normalizeExample, SAMPLE_RESPONSE } = require('../examples/provider.cjs')
const {
  GLM_URL,
  CODEX_URL,
  CODEX_RESET_CREDITS_URL,
  FIVE_HOUR_MS,
  WEEKLY_MS,
  toEpochMs,
  clampPercent,
  parseGlmPayload,
  parseCodexPayload,
  fetchCodexQuota,
  fetchGlmQuota,
  fetchQuota
} = require('../src/quota.cjs')
const {
  levelForUsed,
  formatCountdown,
  formatRefreshIn,
  creditExpiryTooltip,
  formatMonthDay,
  daySegments,
  creditExpiryLabel,
  inPeriodResets,
  expectedPercent,
  formatNumber
} = require('../desktop/quota-format.js')
const {
  restoreBounds,
  resizeBounds,
  moveBounds,
  dockEdge, dockBounds, containsPoint, normalizeEdgeLength,
  DEFAULT_WIDTH,
  DEFAULT_HEIGHT
} = require('../desktop/layout.js')
const {
  FONT_SIZES,
  normalizeTuning,
  normalizeSettingsView,
  CARD_OPACITIES,
  normalizePreferences,
  applyPreferencesPatch
} = require('../desktop/preferences.cjs')

function stubContext(overrides = {}) {
  return {
    fetch: async () => {
      throw new Error('no fetch configured')
    },
    readFile: async () => {
      const error = new Error('ENOENT')
      error.code = 'ENOENT'
      throw error
    },
    env: {},
    home: '/home/test',
    projectDir: '/project',
    sleep: async () => {},
    timeoutMs: 1000,
    attempts: 1,
    ...overrides
  }
}

const GLM_SAMPLE = {
  success: true,
  data: {
    level: 'lite',
    limits: [
      { type: 'TIME_LIMIT', usage: 100, currentValue: 12, remaining: 88 },
      { type: 'TOKENS_LIMIT', percentage: 30, nextResetTime: 1795154428640 }
    ]
  }
}

test('fictional provider yields a renderer-ready quota window without I/O', () => {
  const result = normalizeExample(SAMPLE_RESPONSE, 1000)
  assert.equal(result.windows[0].usedPercent, 30)
  assert.equal(result.windows[0].resetAt, 1000 + 90 * 60_000)
})

const CODEX_SAMPLE = {
  plan_type: 'pro',
  rate_limit: {
    primary_window: { used_percent: 28, reset_at: 1799999999 },
    secondary_window: { used_percent: 81, reset_at: 1800681599 }
  },
  rate_limit_reset_credits: { available_count: 3 }
}

test('toEpochMs 区分毫秒与秒', () => {
  assert.equal(toEpochMs(1799999999999), 1799999999999)
  assert.equal(toEpochMs(1799999999), 1799999999000)
  assert.equal(toEpochMs(0), null)
  assert.equal(toEpochMs('abc'), null)
  assert.equal(toEpochMs(null), null)
})

test('clampPercent 限制在 0-100', () => {
  assert.equal(clampPercent(120), 100)
  assert.equal(clampPercent(-3), 0)
  assert.equal(clampPercent(63.5), 63.5)
  assert.equal(clampPercent('n/a'), 0)
})

test('parseGlmPayload 解析 5h 窗口与 MCP 余额标签', () => {
  const data = parseGlmPayload(GLM_SAMPLE)
  assert.equal(data.level, 'lite')
  assert.deepEqual(data.tokenWindow, {
    usedPercent: 30,
    resetAt: 1795154428640,
    periodMs: FIVE_HOUR_MS
  })
  assert.deepEqual(data.others, [
    { type: 'TIME_LIMIT', label: 'MCP 余额', total: 100, current: 12, remaining: 88 }
  ])
})

test('parseGlmPayload MCP_LIMIT 保留调用配额标签', () => {
  const data = parseGlmPayload({
    success: true,
    data: { level: '', limits: [{ type: 'MCP_LIMIT', usage: 150, currentValue: 12, remaining: 138 }] }
  })
  assert.equal(data.others[0].label, 'MCP 调用配额')
})

test('GLM errors do not forward the raw service message', () => {
  assert.throws(() => parseGlmPayload({ success: false, msg: 'synthetic raw error' }), {
    message: 'GLM 接口拒绝了查询'
  })
})

test('parseCodexPayload pro 档解析双窗口与重置券', () => {
  const data = parseCodexPayload(CODEX_SAMPLE)
  assert.equal(data.planType, 'pro')
  assert.deepEqual(data.windows, [
    {
      id: 'primary_window',
      label: '5h 窗口',
      usedPercent: 28,
      resetAt: 1799999999000,
      periodMs: FIVE_HOUR_MS
    },
    {
      id: 'secondary_window',
      label: '周窗口',
      usedPercent: 81,
      resetAt: 1800681599000,
      periodMs: WEEKLY_MS
    }
  ])
  assert.equal(data.credits, 3)
})

test('parseCodexPayload prolite 主窗口按每周显示', () => {
  const data = parseCodexPayload({
    plan_type: 'prolite',
    rate_limit: {
      primary_window: { used_percent: 4, reset_at: 1795697337 }
    },
    rate_limit_reset_credits: { available_count: 2 }
  })
  assert.equal(data.planType, 'prolite')
  assert.equal(data.windows.length, 1)
  assert.equal(data.windows[0].id, 'primary_window')
  assert.equal(data.windows[0].label, '每周')
  assert.equal(data.windows[0].resetAt, 1795697337000)
})

test('Codex 优先使用服务返回的有效窗口时长，缺失时保留旧版回退', () => {
  const team = parseCodexPayload({
    plan_type: 'team',
    rate_limit: { primary_window: {
      used_percent: 1, reset_at: 1800000000, limit_window_seconds: 604800
    }, secondary_window: null }
  })
  assert.deepEqual(team.windows.map(({ id, label, periodMs }) => ({ id, label, periodMs })), [
    { id: 'primary_window', label: '周窗口', periodMs: WEEKLY_MS }
  ])
  const dual = parseCodexPayload({
    plan_type: 'pro',
    rate_limit: {
      primary_window: { used_percent: 28, reset_at: 1800000000, limit_window_seconds: 18000 },
      secondary_window: { used_percent: 81, reset_at: 1800600000, limit_window_seconds: 604800 }
    }
  })
  assert.deepEqual(dual.windows.map(w => [w.label, w.periodMs]), [
    ['5h 窗口', FIVE_HOUR_MS], ['周窗口', WEEKLY_MS]
  ])
  assert.deepEqual(parseCodexPayload(CODEX_SAMPLE).windows.map(w => w.periodMs), [FIVE_HOUR_MS, WEEKLY_MS])
  assert.equal(parseCodexPayload({
    plan_type: 'prolite', rate_limit: { primary_window: { used_percent: 1, reset_at: 1800000000 } }
  }).windows[0].periodMs, WEEKLY_MS)
  for (const invalid of [0, -1, 1.5, '604800', 604801, Number.MAX_SAFE_INTEGER]) {
    const result = parseCodexPayload({
      plan_type: 'team', rate_limit: { primary_window: {
        used_percent: 1, reset_at: 1800000000, limit_window_seconds: invalid
      } }
    }).windows[0]
    assert.equal(result.periodMs, null, String(invalid))
    assert.equal(result.label, '配额窗口', String(invalid))
  }
})

test('parseCodexPayload 缺少 rate_limit 时报错', () => {
  assert.throws(() => parseCodexPayload({ plan_type: 'pro' }), /未获取到配额数据/)
})

test('parseGlmPayload 附带 5h 时间进度周期', () => {
  const data = parseGlmPayload(GLM_SAMPLE)
  assert.equal(data.tokenWindow.periodMs, FIVE_HOUR_MS)
})

test('parseCodexPayload prolite 主窗口按每周周期', () => {
  const data = parseCodexPayload({
    plan_type: 'prolite',
    rate_limit: { primary_window: { used_percent: 4, reset_at: 1795697337 } }
  })
  assert.equal(data.windows[0].periodMs, WEEKLY_MS)
})

test('expectedPercent 按已流逝时间推算预期用量', () => {
  const now = 10000000
  // 5h 窗口剩 2h → 已过 3h → 60%。
  assert.equal(expectedPercent(now + 2 * 3600 * 1000, 5 * 3600 * 1000, now), 60)
  // 剩余超过整个窗口（数据异常）→ 0。
  assert.equal(expectedPercent(now + 10 * 3600 * 1000, 5 * 3600 * 1000, now), 0)
  // 已过重置点 → 100。
  assert.equal(expectedPercent(now - 1000, 5 * 3600 * 1000, now), 100)
  assert.equal(expectedPercent(null, 5 * 3600 * 1000, now), null)
  assert.equal(expectedPercent(now + 1000, 0, now), null)
})

test('formatNumber 整数原样、小数最多两位', () => {
  assert.equal(formatNumber(2), '2')
  assert.equal(formatNumber(2.4), '2.4')
  assert.equal(formatNumber(2.456), '2.46')
  assert.equal(formatNumber('n/a'), '—')
})

test('fetchQuota 双家成功', async () => {
  const result = await fetchQuota(
    stubContext({
      env: { GLM_API_KEY: 'glm-key' },
      readFile: async (file) => {
        if (file.endsWith('auth.json'))
          return JSON.stringify({ tokens: { access_token: 't', account_id: 'a' } })
        const error = new Error('ENOENT')
        error.code = 'ENOENT'
        throw error
      },
      fetch: async (url) => ({
        ok: true,
        status: 200,
        json: async () => (url === GLM_URL ? GLM_SAMPLE : CODEX_SAMPLE)
      })
    })
  )
  assert.equal(result.glm.error, null)
  assert.equal(result.glm.data.tokenWindow.usedPercent, 30)
  assert.equal(result.glm.data.others[0].label, 'MCP 余额')
  assert.equal(result.codex.error, null)
  assert.equal(result.codex.data.windows[0].usedPercent, 28)
})

test('fetchQuota 一家失败不影响另一家', async () => {
  const result = await fetchQuota(
    stubContext({
      env: { GLM_API_KEY: 'glm-key' },
      readFile: async (file) => {
        if (file.endsWith('auth.json'))
          return JSON.stringify({ tokens: { access_token: 't', account_id: 'a' } })
        const error = new Error('ENOENT')
        error.code = 'ENOENT'
        throw error
      },
      fetch: async (url) => {
        if (url === GLM_URL) return { ok: true, status: 200, json: async () => GLM_SAMPLE }
        throw new TypeError('fetch failed')
      }
    })
  )
  assert.equal(result.glm.data.tokenWindow.usedPercent, 30)
  assert.equal(result.codex.error, '网络请求失败')
  assert.equal(result.codex.data, null)
})

test('Codex 401 和 403 不推断密钥过期或泄露响应', async () => {
  for (const [status, message] of [
    [401, '认证失败（HTTP 401）'],
    [403, '访问被拒绝（HTTP 403），请检查账号权限或网络环境']
  ]) {
    const ctx = stubContext({
      skipGlm: true,
      readFile: async () => JSON.stringify({ tokens: { access_token: 'fixture', account_id: 'fixture' } }),
      fetch: async () => ({ ok: false, status, json: async () => { throw new Error('private response') } })
    })
    const result = await fetchQuota(ctx)
    assert.equal(result.codex.error, message)
  }
})

test('fetchQuota 按退避重试后成功', async () => {
  const sleeps = []
  let calls = 0
  const result = await fetchQuota(
    stubContext({
      attempts: 3,
      env: { GLM_API_KEY: 'glm-key' },
      readFile: async (file) => {
        if (file.endsWith('auth.json'))
          return JSON.stringify({ tokens: { access_token: 't', account_id: 'a' } })
        const error = new Error('ENOENT')
        error.code = 'ENOENT'
        throw error
      },
      fetch: async (url) => {
        if (url === CODEX_URL) return { ok: true, status: 200, json: async () => CODEX_SAMPLE }
        if (url === CODEX_RESET_CREDITS_URL)
          return { ok: true, status: 200, json: async () => ({ credits: [] }) }
        calls++
        if (calls < 3) return { ok: false, status: 502, json: async () => ({}) }
        return { ok: true, status: 200, json: async () => GLM_SAMPLE }
      },
      sleep: async (ms) => sleeps.push(ms)
    })
  )
  assert.equal(result.glm.error, null)
  assert.equal(calls, 3)
  assert.deepEqual(sleeps, [2000, 4000])
})

test('fetchQuota 缺少认证时给出可读错误', async () => {
  const result = await fetchQuota(stubContext())
  assert.equal(result.glm.error, '请在右键菜单配置 API Key')
  assert.match(result.codex.error, /未找到 Codex 登录信息/)
})

test('GLM only uses explicitly configured credentials', async () => {
  const visited = []
  const result = await fetchQuota(stubContext({
    readFile: async (file) => {
      visited.push(file)
      if (file === path.join('/project', '.env')) return 'GLM_API_KEY=synthetic-fixture\n'
      throw new Error('ENOENT')
    },
    fetch: async (url, options) => {
      assert.equal(url, GLM_URL)
      assert.equal(options.headers.Authorization, 'synthetic-fixture')
      assert.equal(options.redirect, 'error')
      return { ok: true, json: async () => GLM_SAMPLE }
    }
  }))
  assert.equal(result.glm.error, null)
  assert.equal(visited.some((file) => file.includes('.claude')), false)
})

test('GLM credential priority is environment, encrypted store, then project file', async () => {
  async function authorization(env, saved) {
    let header
    await fetchGlmQuota(stubContext({
      env,
      readStoredGlmKey: async () => saved,
      readFile: async () => 'GLM_API_KEY=fixture-dotenv\n',
      fetch: async (_url, { headers }) => {
        header = headers.Authorization
        return { ok: true, json: async () => GLM_SAMPLE }
      }
    }))
    return header
  }
  assert.equal(await authorization({ GLM_API_KEY: 'fixture-env' }, 'fixture-saved'), 'fixture-env')
  assert.equal(await authorization({}, 'fixture-saved'), 'fixture-saved')
  assert.equal(await authorization({}, ''), 'fixture-dotenv')
})

test('fetchQuota Codex 请求带完整浏览器头', async () => {
  const headers = {}
  await fetchQuota(
    stubContext({
      env: { GLM_API_KEY: 'k' },
      readFile: async (file) => {
        if (file.endsWith('auth.json'))
          return JSON.stringify({ tokens: { access_token: 'tok', account_id: 'acc' } })
        const error = new Error('ENOENT')
        error.code = 'ENOENT'
        throw error
      },
      fetch: async (url, options) => {
        if (url === CODEX_URL) Object.assign(headers, options.headers)
        return {
          ok: true,
          status: 200,
          json: async () => (url === GLM_URL ? GLM_SAMPLE : CODEX_SAMPLE)
        }
      }
    })
  )
  assert.equal(headers.Authorization, 'Bearer tok')
  assert.equal(headers['ChatGPT-Account-Id'], 'acc')
  assert.equal(headers.Referer, 'https://chatgpt.com/')
})

test('账号回调仅在主进程使用，不进入额度结果；认证缺失时通知清空', async () => {
  const observed = []
  const workspace = 'fictional-workspace-for-history'
  const member = 'fictional-member-for-history'
  const identity = { workspaceId: workspace, userId: member }
  const token = 'fictional-token-for-test'
  const idToken = 'header.' + Buffer.from(JSON.stringify({
    'https://api.openai.com/auth': { chatgpt_account_id: workspace, chatgpt_user_id: member }
  })).toString('base64url') + '.signature'
  const ctx = stubContext({
    readFile: async () => JSON.stringify({ tokens: { access_token: token, account_id: workspace, id_token: idToken } }),
    onCodexAccount: async account => observed.push(account),
    fetch: async () => ({ ok: true, json: async () => CODEX_SAMPLE })
  })
  const result = await fetchCodexQuota(ctx)
  assert.deepEqual(observed, [identity])
  assert.equal(JSON.stringify(result).includes(workspace), false)
  assert.equal(JSON.stringify(result).includes(member), false)
  assert.equal(JSON.stringify(result).includes(token), false)
  await assert.rejects(fetchCodexQuota({ ...ctx, readFile: async () => { throw new Error('missing') } }))
  assert.deepEqual(observed, [identity, null])
  const failed = await fetchQuota({
    ...ctx, onCodexAccount: async () => { throw new Error(member) }
  })
  assert.equal(failed.codex.error, '无法安全隔离 Codex 历史')
  assert.equal(JSON.stringify(failed).includes(member), false)
})

test('成员及工作区缺失、冲突或令牌损坏时不绑定历史，令牌轮换不更换成员', async () => {
  const workspace = 'fictional-shared-workspace'
  const member = 'fictional-member-a'
  const jwt = (auth, nonce = 0) => 'header.' + Buffer.from(JSON.stringify({
    'https://api.openai.com/auth': auth, nonce
  })).toString('base64url') + '.signature'
  const valid = { chatgpt_account_id: workspace, chatgpt_user_id: member }
  async function identity(idToken, accessToken = 'opaque-fixture') {
    let seen = 'not-called'
    await fetchCodexQuota(stubContext({
      readFile: async () => JSON.stringify({
        tokens: { id_token: idToken, access_token: accessToken, account_id: workspace }
      }),
      onCodexAccount: async value => { seen = value },
      fetch: async () => ({ ok: true, json: async () => CODEX_SAMPLE })
    }))
    return seen
  }
  const expected = { workspaceId: workspace, userId: member }
  assert.deepEqual(await identity(jwt(valid, 1)), expected)
  assert.deepEqual(await identity(jwt(valid, 2)), expected)
  assert.deepEqual(await identity(jwt(valid, 1), jwt(valid, 11)), expected)
  assert.deepEqual(await identity(jwt(valid, 2), jwt(valid, 12)), expected)
  assert.deepEqual(await identity(jwt({ chatgpt_account_id: workspace, user_id: member })), expected)
  for (const malformed of [
    '', 'broken.token.signature', jwt({ chatgpt_account_id: workspace }),
    jwt({ chatgpt_user_id: member }), jwt({ ...valid, chatgpt_account_id: 'different-workspace' }),
    jwt({ ...valid, chatgpt_user_id: '  ' })
  ]) assert.equal(await identity(malformed), null)
  assert.equal(await identity(jwt(valid), jwt({ ...valid, chatgpt_user_id: 'different-member' })), null)
  assert.equal(await identity(jwt(valid), jwt({ ...valid, chatgpt_account_id: 'different-workspace' })), null)
  assert.equal(await identity(jwt(valid), 'bad.!payload.signature'), null)
})

test('工作区切换使用新 access token，按同名成员字段核对而不混淆不同用户字段', async () => {
  const jwt = auth => 'header.' + Buffer.from(JSON.stringify({
    'https://api.openai.com/auth': auth
  })).toString('base64url') + '.signature'
  const old = { chatgpt_account_id: 'fictional-personal', chatgpt_user_id: 'fictional-member' }
  const current = {
    chatgpt_account_id: 'fictional-team', chatgpt_user_id: 'fictional-member', user_id: 'fictional-auth-user'
  }
  async function identity(idClaims, accessClaims) {
    let seen
    await fetchCodexQuota(stubContext({
      readFile: async () => JSON.stringify({ tokens: {
        id_token: jwt(idClaims), access_token: accessClaims ? jwt(accessClaims) : 'opaque-fixture',
        account_id: 'fictional-team'
      } }),
      onCodexAccount: async value => { seen = value },
      fetch: async () => ({ ok: true, json: async () => CODEX_SAMPLE })
    }))
    return seen
  }
  const expected = { workspaceId: 'fictional-team', userId: 'fictional-member' }
  assert.deepEqual(await identity(old, current), expected)
  assert.deepEqual(await identity({ ...old, chatgpt_account_id: 'fictional-team' }, current), expected)
  assert.deepEqual(await identity({ ...old, user_id: 'fictional-auth-user' }, current), expected)
  assert.deepEqual(await identity(
    { chatgpt_account_id: 'fictional-personal', user_id: 'fictional-auth-user' },
    { chatgpt_account_id: 'fictional-team', user_id: 'fictional-auth-user' }
  ), { workspaceId: 'fictional-team', userId: 'fictional-auth-user' })
  assert.deepEqual(await identity(
    { chatgpt_account_id: 'fictional-personal', user_id: 'fictional-member' },
    { chatgpt_account_id: 'fictional-team', chatgpt_user_id: 'fictional-member' }
  ), expected)
  assert.deepEqual(await identity(old,
    { chatgpt_account_id: 'fictional-team', user_id: 'fictional-member' }), expected)
  assert.equal(await identity(old, null), null)
  assert.equal(await identity(old, { ...current, chatgpt_account_id: 'other' }), null)
  assert.equal(await identity(old, { ...current, chatgpt_user_id: 'different-member' }), null)
  assert.equal(await identity(old, { chatgpt_account_id: 'fictional-team', user_id: 'fictional-auth-user' }), null)
  assert.equal(await identity({ ...old, chatgpt_account_id: 'fictional-team' },
    { chatgpt_account_id: 'fictional-team', user_id: 'fictional-auth-user' }), null)
  assert.equal(await identity({ ...old, user_id: 'fictional-auth-user' },
    { chatgpt_account_id: 'fictional-team', user_id: 'fictional-auth-user' }), null)
  assert.equal(await identity(
    { chatgpt_account_id: 'fictional-personal', user_id: 'fictional-auth-user' }, current
  ), null)
  assert.equal(await identity({ ...old, user_id: 'id-auth-user' }, current), null)
})

test('Codex 重置券到期明细独立降级，只在有券时查询', async () => {
  const urls = []
  let count = 2
  let detailsOk = true
  const expiry = new Date(2026, 10, 24, 12).toISOString()
  const ctx = stubContext({
    readFile: async () => JSON.stringify({ tokens: { access_token: 't', account_id: 'a' } }),
    fetch: async (url) => {
      urls.push(url)
      if (url === CODEX_URL) return { ok: true, json: async () => ({
        ...CODEX_SAMPLE, rate_limit_reset_credits: { available_count: count }
      }) }
      if (!detailsOk) return { ok: false, status: 503 }
      return { ok: true, json: async () => ({ credits: [
        { status: 'available', expires_at: expiry },
        { status: 'redeemed', expires_at: expiry },
        { status: 'available', expires_at: 'invalid' }
      ] }) }
    }
  })
  const data = await fetchCodexQuota(ctx)
  assert.deepEqual(urls, [CODEX_URL, CODEX_RESET_CREDITS_URL])
  assert.deepEqual(data.creditExpiries, [Date.parse(expiry), null])
  assert.equal(creditExpiryTooltip(data.credits, data.creditExpiries),
    '重置券到期日期\n2026-11-24 · 1 张\n1 张到期日期未知')
  detailsOk = false
  const fallback = await fetchCodexQuota(ctx)
  assert.equal(fallback.credits, 2)
  assert.equal(creditExpiryTooltip(fallback.credits, fallback.creditExpiries), '到期日期未知')
  count = 0
  urls.length = 0
  await fetchCodexQuota(ctx)
  assert.deepEqual(urls, [CODEX_URL])
})

test('levelForUsed 阈值一致', () => {
  assert.equal(levelForUsed(0), 'green')
  assert.equal(levelForUsed(74.9), 'green')
  assert.equal(levelForUsed(75), 'yellow')
  assert.equal(levelForUsed(89.9), 'yellow')
  assert.equal(levelForUsed(90), 'red')
})

test('formatCountdown 输出一致', () => {
  assert.equal(formatCountdown(0), '即将重置')
  assert.equal(formatCountdown(-5000), '即将重置')
  assert.equal(formatCountdown(62 * 60000 + 5000), '1小时02分')
  assert.equal(formatCountdown((26 * 60 + 3) * 60000), '1天02小时03分')
})

test('formatMonthDay 输出 MM-DD', () => {
  assert.equal(formatMonthDay(new Date(2026, 10, 25, 8, 30).getTime()), '11-25')
})

test('daySegments 按本地自然日切块，首尾不满一天', () => {
  // 周期从 11-25 15:42 起，7 天后在 12-02 15:42 重置。
  const resetAt = new Date(2026, 11, 2, 15, 42).getTime()
  const periodMs = 7 * 24 * 3600 * 1000
  const segments = daySegments(resetAt, periodMs)
  assert.deepEqual(
    segments.map((segment) => segment.label),
    ['11-25', '11-26', '11-27', '11-28', '11-29', '11-30', '12-01', '12-02']
  )
  assert.equal(segments[0].start, resetAt - periodMs)
  assert.equal(segments.at(-1).end, resetAt)
  // 每个内部边界都是本地零点；总时长守恒，首尾两块都小于 24h。
  for (const segment of segments.slice(0, -1))
    assert.deepEqual(
      [new Date(segment.end).getHours(), new Date(segment.end).getMinutes()],
      [0, 0]
    )
  assert.equal(
    segments.reduce((total, segment) => total + segment.end - segment.start, 0),
    periodMs
  )
  assert.ok(segments[0].end - segments[0].start < 24 * 3600 * 1000)
  assert.ok(segments.at(-1).end - segments.at(-1).start < 24 * 3600 * 1000)
  // 当天块：now 落在标签对应的自然日内。
  const now = new Date(2026, 10, 29, 15, 0).getTime()
  const current = segments.find((segment) => now >= segment.start && now < segment.end)
  assert.equal(current.label, '11-29')
})

test('daySegments 起点恰为零点时不产生零块，超长窗口返回空', () => {
  const resetAt = new Date(2026, 11, 2, 0, 0).getTime()
  const dayMs = 24 * 3600 * 1000
  const segments = daySegments(resetAt, 7 * dayMs)
  assert.equal(segments.length, 7)
  assert.equal(segments[0].start, resetAt - 7 * dayMs)
  assert.deepEqual(daySegments(resetAt, 40 * dayMs, 16), [])
  assert.deepEqual(daySegments(null, 7 * dayMs), [])
})

test('creditExpiryLabel 描述最近一张可用券的到期', () => {
  const now = new Date(2026, 10, 25, 12).getTime()
  const day = 86400 * 1000
  assert.equal(creditExpiryLabel([now + 3 * day], now), '下一张重置券到期：3 天后')
  assert.equal(creditExpiryLabel([now + 5 * day, now + 26 * 3600 * 1000], now), '下一张重置券到期：1 天后')
  assert.equal(creditExpiryLabel([now + 3 * 3600 * 1000], now), '下一张重置券到期：3 小时后')
  assert.equal(creditExpiryLabel([now + 60 * 1000], now), '下一张重置券到期：1 小时内')
  assert.equal(creditExpiryLabel([now - 1000], now), '下一张重置券即将到期')
  assert.equal(creditExpiryLabel([null], now), '下一张重置券到期：时间未知')
  assert.equal(creditExpiryLabel([], now), '下一张重置券到期：时间未知')
})

test('inPeriodResets 只保留本周期内未过期的券并按天去重', () => {
  const now = new Date(2026, 10, 25, 12).getTime()
  const day = 86400 * 1000
  const resetAt = now + 3 * day
  const resets = inPeriodResets(
    [now + 9 * day, now - day, now + 26 * 3600 * 1000, now + 27 * 3600 * 1000, null, resetAt],
    resetAt,
    7 * day,
    now
  )
  assert.equal(resets.length, 1)
  assert.ok(Math.abs(resets[0].percent - (122 / 168) * 100) < 0.01)
  assert.deepEqual(inPeriodResets([now + 3600 * 1000], now + 1800 * 1000, 5 * 3600 * 1000, now), [])
  assert.deepEqual(inPeriodResets(undefined, resetAt, 7 * day, now), [])
})

test('下周菱形按完整七天定位，只展示下周内的到期时刻', () => {
  const week = 7 * 86400000
  const start = Date.UTC(2026, 11, 20, 0, 15)
  const now = start - 2 * 86400000
  const end = start + week
  const dates = [end, start - 1, start, start + 3600000, start, start + week / 2, null]
  const markers = inPeriodResets(dates, end, week, now)
  assert.deepEqual(markers.map(m => m.at), [start, start + 3600000, start + week / 2])
  assert.equal(markers[0].percent, 0)
  assert.equal(markers[2].percent, 50)
  assert.deepEqual(inPeriodResets([start - 1, end], end, week, now), [])
})

test('formatRefreshIn 分钟取整', () => {
  assert.equal(formatRefreshIn(300000), '5 分钟后刷新')
  assert.equal(formatRefreshIn(20000), '1 分钟内刷新')
  assert.equal(formatRefreshIn(0), '即将刷新')
})

test('设置窗口恢复位置和分页，过滤越界或未知的保存值', () => {
  const view = { bounds: { x: -440, y: 10, width: 400, height: 550 }, page: 'providers', chartPage: 'tuning' }
  assert.deepEqual(normalizeSettingsView(view), view)
  assert.deepEqual(normalizeSettingsView({ bounds: { ...view.bounds, x: Infinity }, page: 'invalid', chartPage: {} }),
    { bounds: null, page: 'general', chartPage: 'display' })
  assert.equal(normalizeSettingsView({ bounds: { ...view.bounds, width: -1 } }).bounds, null)
})

test('restoreBounds 默认落在主工作区右下角', () => {
  const area = { x: 0, y: 0, width: 1920, height: 1080 }
  const bounds = restoreBounds(null, [area])
  assert.equal(DEFAULT_WIDTH, 400)
  assert.equal(bounds.width, DEFAULT_WIDTH)
  assert.equal(restoreBounds({ x: 20, y: 20, width: 320, height: 360 }, [area]).width, 320)
  assert.equal(restoreBounds(null, [{ x: 0, y: 0, width: 350, height: 600 }]).width, 350)
  assert.equal(bounds.height, DEFAULT_HEIGHT)
  assert.equal(bounds.x, 1920 - bounds.width - 24)
  assert.equal(bounds.y, 1080 - bounds.height - 24)
})

test('restoreBounds 离屏位置收回可见区', () => {
  const area = { x: 0, y: 0, width: 1920, height: 1080 }
  const bounds = restoreBounds({ x: -500, y: 4000, width: 300, height: 320 }, [area])
  assert.ok(bounds.x >= 0 && bounds.x + bounds.width <= 1920)
  assert.ok(bounds.y >= 0 && bounds.y + bounds.height <= 1080)
})

test('resizeBounds 边缘缩放并保持最小尺寸', () => {
  const start = { x: 100, y: 100, width: 300, height: 320 }
  const workArea = { x: 0, y: 0, width: 1920, height: 1080 }
  const east = resizeBounds(start, 'e', 50, 0, workArea)
  assert.deepEqual([east.x, east.width], [100, 350])
  // 左边缘向右拖：缩到最小宽度，右缘不动。
  const shrink = resizeBounds(start, 'w', 5000, 0, workArea)
  assert.deepEqual([shrink.x, shrink.width], [140, 260])
  // 左边缘向左拖出屏幕：贴住工作区左缘，右缘不动。
  const grow = resizeBounds(start, 'w', -5000, 0, workArea)
  assert.deepEqual([grow.x, grow.width], [0, 400])
})

test('moveBounds 拖出屏幕仍保留可抓回边缘', () => {
  const start = { x: 900, y: 500, width: 300, height: 320 }
  const moved = moveBounds(start, -10000, 0, [{ x: 0, y: 0, width: 1920, height: 1080 }])
  assert.equal(moved.x, -300 + 32)
  assert.equal(moved.y, 500)
})

test('贴边判定支持负坐标、任务栏及角落，远离四边不吸附', () => {
  const area = { x: -1600, y: 40, width: 1600, height: 960 }
  const box = { x: -800, y: 220, width: 400, height: 360 }
  const point = { x: -600, y: 300 }
  assert.equal(dockEdge(box, area, point), null)
  assert.equal(dockEdge({ ...box, x: -1587 }, area, point), null)
  assert.equal(dockEdge({ ...box, x: -1588 }, area, point), 'left')
  assert.equal(dockEdge({ ...box, x: -387 }, area, point), 'right')
  assert.equal(dockEdge({ ...box, y: 40 }, area, point), 'top')
  assert.equal(dockEdge({ ...box, y: 636 }, area, point), 'bottom')
  assert.equal(dockEdge({ ...box, x: -1650, y: 40 }, area, { x: -1500, y: 46 }), 'top')
  assert.equal(dockBounds(box, area, 'unknown'), null)
})

test('迷你条沿停靠窗口居中，展开窗口留在同一工作区', () => {
  const area = { x: -1600, y: 40, width: 1600, height: 960 }
  const box = { x: -800, y: 220, width: 400, height: 360 }
  for (const [edge, x, y, width, height] of [
    ['left', -1600, 352, 44, 96], ['right', -44, 352, 44, 96],
    ['top', -648, 40, 96, 40], ['bottom', -648, 960, 96, 40]
  ]) {
    const { full, tab } = dockBounds(box, area, edge)
    assert.deepEqual(tab, { x, y, width, height })
    assert.ok(containsPoint(full, tab))
    assert.ok(containsPoint(full, { x: x + width - 1, y: y + height - 1 }))
    assert.ok(!containsPoint(tab, { x: x + width, y }))
    assert.deepEqual(dockBounds(full, area, edge).full, full)
  }
  assert.deepEqual(dockBounds({ ...box, width: 2000, y: -550 }, area, 'left').full,
    { x: -1600, y: 40, width: 1600, height: 360 })
})

test('贴边条长度只改变长边，超出原窗口时仍留在工作区内', () => {
  const area = { x: -800, y: 40, width: 800, height: 640 }
  const box = { x: -260, y: 40, width: 260, height: 180 }
  for (const bad of [79, Number.MAX_SAFE_INTEGER + 1, 123.5, NaN, '120', null]) assert.equal(normalizeEdgeLength(bad), 96)
  assert.equal(normalizeEdgeLength(401), 401)
  assert.equal(dockBounds(box, area, 'right', 1200).tab.height, area.height)
  assert.equal(dockBounds(box, area, 'top', 1200).tab.width, area.width)
  const vertical = dockBounds(box, area, 'right', 400)
  assert.deepEqual(vertical.tab, { x: -44, y: 40, width: 44, height: 400 })
  assert.deepEqual(vertical.full, box)
  assert.deepEqual(dockBounds(box, area, 'bottom', 400).tab, { x: -400, y: 640, width: 400, height: 40 })
  assert.equal(dockBounds(box, area, 'top', 80).tab.width, 80)
})

test('normalizePreferences 填充默认值并拒绝非法字段', () => {
  const defaults = normalizePreferences(null)
  assert.deepEqual(defaults, {
    theme: 'dark',
    tuning: normalizeTuning(),
    fontSize: 'medium',
    showMcp: false,
    codexDaily: true,
    showRemaining: false,
    balanceChart: 'off',
    rateChart: 'off',
    showForecast: true,
    showRecommended: true,
    showLastWeek: false,
    dailyUsageMode: 'off',
    rateLogScale: false,
    predictRate: false,
    cardOpacity: 'medium',
    visible: ['glm', 'codex'],
    collapsed: { glm: false, codex: false },
    order: ['glm', 'codex']
  })
  assert.equal(FONT_SIZES[defaults.fontSize].px, 15)
  assert.equal(CARD_OPACITIES[defaults.cardOpacity].alpha, 0.82)
  assert.equal(CARD_OPACITIES.solid.alpha, 1)
  const weird = normalizePreferences({
    fontSize: 'huge',
    showMcp: 'yes',
    cardOpacity: 'invisible',
    visible: 'nope',
    collapsed: { glm: 1 },
    order: ['glm']
  })
  assert.deepEqual(weird, defaults)
})

test('自定义字号与不透明度可恢复，越界或非整数输入保留原值', () => {
  const custom = applyPreferencesPatch(normalizePreferences(null), { fontSize: 19, cardOpacity: 73 })
  assert.equal(custom.fontSize, 19)
  assert.equal(custom.cardOpacity, 73)
  assert.deepEqual(normalizePreferences(JSON.parse(JSON.stringify(custom))), custom)
  assert.deepEqual(applyPreferencesPatch(custom, { fontSize: 9, cardOpacity: 101 }), custom)
  assert.deepEqual(applyPreferencesPatch(custom, { fontSize: 15.5, cardOpacity: -1 }), custom)
  assert.equal(applyPreferencesPatch(custom, { cardOpacity: 0 }).cardOpacity, 0)
})

test('theme persists on restore and survives unrelated preference updates', () => {
  assert.equal(normalizePreferences({}).theme, 'dark')
  assert.equal(normalizePreferences({ fontSize: 'large' }).theme, 'dark')
  for (const theme of ['dark', 'light', 'system']) {
    const saved = normalizePreferences(JSON.parse(JSON.stringify({ theme })))
    assert.equal(saved.theme, theme)
    assert.equal(applyPreferencesPatch(saved, { cardOpacity: 'solid' }).theme, theme)
  }
  const light = applyPreferencesPatch(normalizePreferences(null), { theme: 'light' })
  assert.equal(normalizePreferences(JSON.parse(JSON.stringify(light))).theme, 'light')
  assert.equal(applyPreferencesPatch(light, { cardOpacity: 'solid' }).theme, 'light')
  assert.equal(applyPreferencesPatch(light, { theme: '__proto__' }).theme, 'light')
  assert.equal(normalizePreferences({ theme: 'invalid' }).theme, 'dark')
})

test('主窗口和贴边条共用的余量模式可恢复，忽略非法更新', () => {
  const usage = normalizePreferences(null)
  const remaining = applyPreferencesPatch(usage, { showRemaining: true })
  assert.equal(normalizePreferences(remaining).showRemaining, true)
  assert.equal(applyPreferencesPatch(remaining, { showRemaining: 'false' }).showRemaining, true)
  assert.equal(applyPreferencesPatch(remaining, { showRemaining: false }).showRemaining, false)
})

test('normalizePreferences 接受合法偏好', () => {
  const preferences = normalizePreferences({
    fontSize: 'large',
    showMcp: true,
    collapsed: { glm: true },
    order: ['codex', 'glm']
  })
  assert.equal(preferences.fontSize, 'large')
  assert.equal(preferences.showMcp, true)
  assert.deepEqual(preferences.collapsed, { glm: true, codex: false })
  assert.deepEqual(preferences.order, ['codex', 'glm'])
})

test('applyPreferencesPatch 局部更新并校验顺序排列', () => {
  const base = normalizePreferences(null)
  const collapsed = applyPreferencesPatch(base, { collapsed: { codex: true } })
  assert.deepEqual(collapsed.collapsed, { glm: false, codex: true })
  assert.equal(collapsed.fontSize, 'medium')
  const duplicate = applyPreferencesPatch(base, { order: ['glm', 'glm'] })
  assert.deepEqual(duplicate.order, ['glm', 'codex'])
  const reordered = applyPreferencesPatch(base, {
    order: ['codex', 'glm'],
    fontSize: 'small'
  })
  assert.deepEqual(reordered.order, ['codex', 'glm'])
  assert.equal(reordered.fontSize, 'small')
})

test('applyPreferencesPatch 局部更新不重置已保存的卡片顺序', () => {
  const custom = applyPreferencesPatch(normalizePreferences(null), {
    order: ['codex', 'glm']
  })
  for (const update of [
    { collapsed: { glm: true } },
    { fontSize: 'large' },
    { showMcp: true },
    { cardOpacity: 'solid' },
    { visible: ['glm'] }
  ]) {
    const patched = applyPreferencesPatch(custom, update)
    assert.deepEqual(patched.order, ['codex', 'glm'], JSON.stringify(update))
  }
})

test('visible subset is preserved when all cards are unchecked', () => {
  const one = normalizePreferences({ visible: ['codex'] })
  assert.deepEqual(one.visible, ['codex'])
  assert.deepEqual(applyPreferencesPatch(one, { visible: [] }).visible, ['codex'])
  assert.deepEqual(normalizePreferences({ visible: ['invalid'] }).visible, ['glm', 'codex'])
})
