'use strict'

const fs = require('node:fs/promises')
const assert = require('node:assert/strict')
const os = require('node:os')
const path = require('node:path')
const { pathToFileURL } = require('node:url')
const { app, BrowserWindow, Tray, Menu, nativeImage, ipcMain, screen, safeStorage, session, dialog, shell, nativeTheme } = require('electron')
const { fetchQuota } = require('../src/quota.cjs')
const { MAX_CONFIG, validateConfig, mapResponse, requestJson, connectExtra, privateV4, resolveAddresses } = require('../src/extra-providers.cjs')
const { createHash } = require('node:crypto')
const { createGlmKeyStore } = require('./glm-key-store.cjs')
const { createExtraKeyStore } = require('./extra-key-store.cjs')
const { createExtraApprovalStore, approvalIdentity } = require('./extra-approval-store.cjs')
const { createExtraNetworkGuard } = require('./extra-network-guard.cjs')
const { requestIdentity } = require('./extra-request-identity.cjs')
const { createHistoryScopeStore } = require('./history-scope.cjs')
const { loadSamples, samplesFrom, buildSeries, limitSamples, HISTORY_MS } = require('./quota-history.cjs')
const QuotaFormat = require('./quota-format.js')
const { moveBounds, resizeBounds, restoreBounds, MIN_WIDTH, MIN_HEIGHT } = require('./layout.js')
const {
  FONT_SIZES,
  CHART_HEIGHTS,
  DAILY_USAGE_MODES,
  THEMES,
  CARD_OPACITIES,
  PROVIDER_IDS,
  normalizePreferences,
  applyPreferencesPatch,
  effectiveVisible
} = require('./preferences.cjs')
const { demoQuota } = require('./demo.cjs')
const { createExtraHistory } = require('./extra-history.cjs')
const { createExtraDisplayStore, effectiveDisplay } = require('./extra-display-store.cjs')
const { glmConfig, adaptGlm, isUnmodifiedGlmExample, migrateGlmExamplePreferences, loadGlmCredential } = require('./glm-provider.cjs')

const smoke = process.argv.includes('--smoke-test')
const demo = smoke || process.argv.includes('--demo')
let persistentApprovals = false
let verifyCredentials = !smoke
app.setName(demo ? 'Quota Deck Demo' : 'Quota Deck')
// smoke 的用户数据目录由启动脚本创建并在跑完后删除；直接运行且未指定时退回系统临时目录。
const smokeUserData =
  process.env.QUOTA_DECK_SMOKE_DIR ||
  path.join(os.tmpdir(), `quota-deck-community-smoke-${process.pid}`)
// Smoke and demo never read the real Codex home.
const { configurePaths } = require('./startup-paths.cjs')
const isolatedHome = configurePaths(app, { smoke, demo, env: process.env, smokeUserData })
const layoutFile = path.join(app.getPath('userData'), 'layout.json')
const historyFile = path.join(app.getPath('userData'), 'quota-history.jsonl')
const extraConfigFile = path.join(app.getPath('userData'), 'extra-providers.json')
const displayStore = createExtraDisplayStore(path.join(app.getPath('userData'), 'extra-provider-views.json'))
const glmKeyStore = createGlmKeyStore(path.join(app.getPath('userData'), 'glm-key.enc'), safeStorage)
const extraKeyStore = createExtraKeyStore(app.getPath('userData'), safeStorage)
const approvalStore = createExtraApprovalStore(app.getPath('userData'), safeStorage)
const networkGuard = createExtraNetworkGuard(app.getPath('userData'))
const historyScopeStore = createHistoryScopeStore(path.join(app.getPath('userData'), 'history-scope.enc'), safeStorage)
const keyDialogFile = path.join(__dirname, 'glm-key.html')
const iconDir = path.join(__dirname, '..', 'assets')
const appIconPath = path.join(iconDir, process.platform === 'win32' ? 'icon.ico' : 'icon.png')

const INTERVAL_CHOICES = [1, 5, 10, 30]
const DEFAULT_INTERVAL = 5
const PROVIDER_LABELS = { glm: 'GLM Coding Plan', codex: 'OpenAI Codex' }
const TASKBAR_REASSERT_MS = 2000

let win
let keyDialog
let keyDialogUrl
let keyDialogProvider = null
let keyDialogAutoConnect = null
let smokeAutoConnectHooks = null
let smokeQuitApprovalsHook = null
let keySaving = false
let tray
let intervalMinutes = DEFAULT_INTERVAL
let locked = false
let alwaysOnTop = true
let preferences = normalizePreferences(null)
let providers = { glm: { data: null, error: null, needsAuthorization: true }, codex: null }
let extraProviders = []
let blockedExtraIds = new Set()
let displayOverrides = Object.create(null)
let displaySettingsReady = false
let displaySettingsError = false
const extraHistory = createExtraHistory()
const approvedExtras = new Map()
const suspendedExtras = new Map()
const pendingExtras = new Map()
const extraRefreshes = new Map()
const automaticExtraRefreshes = new Map()
const automaticCredentialIdentities = new Map()
const manualExtraTests = new Set()
const deferredExtraRefreshes = new Map()
const extraRevisions = new Map()
const extraSecurityRevisions = new Map()
const approvalRevocations = new Map()
const approvalStorageFailures = new Set()
const approvalRestores = new Set()
let extraReloadTail = Promise.resolve()
let extraConfigTransition = false
let extraConfigError = null
let duplicateGlmExample = false
const extraIds = () => extraProviders.map(config => config.id)
const providerId = config => config === glmConfig ? 'glm' : config.id
const knownConfig = config => config === glmConfig || extraProviders.includes(config)
function revokeExtra(id, { persist = true } = {}) {
  automaticExtraRefreshes.get(id)?.controller.abort()
  automaticExtraRefreshes.delete(id)
  automaticCredentialIdentities.delete(id)
  if (id !== 'glm') extraHistory.clear(id)
  extraRevisions.set(id, (extraRevisions.get(id) || 0) + 1)
  if (persist) extraSecurityRevisions.set(id, (extraSecurityRevisions.get(id) || 0) + 1)
  approvedExtras.get(id)?.controller.abort()
  suspendedExtras.get(id)?.controller.abort()
  pendingExtras.get(id)?.controller.abort()
  approvedExtras.delete(id)
  suspendedExtras.delete(id)
  pendingExtras.delete(id)
  if (persist && persistentApprovals) {
    const job = approvalStore.clear(id)
    approvalRevocations.set(id, job)
    void job.then(() => approvalStorageFailures.delete(id), () => {
      const firstFailure = !approvalStorageFailures.has(id)
      approvalStorageFailures.add(id)
      publish()
      if (firstFailure && win && !win.isDestroyed() && !shutdownStarted) void dialog.showMessageBox(win, { type: 'error', message: '无法保存授权撤销', detail: '本次运行已停止请求，但撤销未写入，重启后可能恢复旧授权。请先修复用户数据目录权限，再重试撤销。' })
    })
  }
  if (!shutdownStarted && (id === 'glm' || extraProviders.some(config => config.id === id))) {
    providers[id] = { data: null, error: null, needsAuthorization: true }
    publish()
  }
}
async function waitForRevocation(id) {
  const pending = approvalRevocations.get(id)
  if (!pending) return
  await pending
  if (approvalRevocations.get(id) === pending) approvalRevocations.delete(id)
}
async function waitForAllApprovalRevocations() {
  while (true) {
    const jobs = [...approvalRevocations.entries()]
    const outcomes = await Promise.allSettled(jobs.map(([, job]) => job))
    if (outcomes.some(result => result.status === 'rejected') || approvalStorageFailures.size) throw new Error('授权撤销未能保存')
    if (jobs.length === approvalRevocations.size && jobs.every(([id, job]) => approvalRevocations.get(id) === job)) return
  }
}
async function currentCredential(config) {
  if (config === glmConfig) {
    const result = await loadGlmCredential({ env: process.env, readStored: glmKeyStore.read, readFile: file => fs.readFile(file, 'utf8'), projectDir: path.resolve(__dirname, '..') })
    return { credential: result.key, source: result.source }
  }
  let credential = process.env[config.auth.env]
  let source = `环境变量 ${config.auth.env}`
  if (!credential) { credential = await extraKeyStore.read(config); source = '本机加密保存的 API Key' }
  return { credential, source }
}
let refreshing = false
let refreshAfterCurrent = false
let fetchedAt = null
let nextRefreshAt = null
let refreshTimer = null
let gesture = null
let saveTimer
let saving = Promise.resolve()
let storageError = false
let historySaving = Promise.resolve()
let historyError = false
let historyReadError = false
let historyScopeError = false
let historyIdentityError = false
let samples = []
let activeCodexAccount = null
let activeHistoryScope = null
let quitting = false
let shutdownStarted = false

function buildContext() {
  return {
    fetch: (url, options) => session.defaultSession.fetch(url, options),
    readFile: (file) => fs.readFile(file, 'utf8'),
    readStoredGlmKey: glmKeyStore.read,
    env: process.env,
    home: isolatedHome || os.homedir(),
    projectDir: path.resolve(__dirname, '..'),
    sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
    timeoutMs: 15000,
    attempts: 3
  }
}

function state() {
  let charts = []
  if (preferences.showLastWeek || preferences.balanceChart !== 'off' || preferences.rateChart !== 'off') {
    const lastTime = samples.at(-1)?.t
    const windows = providers.codex?.data?.windows || samples.filter((sample) => sample.t === lastTime)
    const predict = !preferences.showLastWeek && preferences.predictRate && preferences.showRecommended && preferences.rateChart !== 'off'
    charts = windows.map(win => buildSeries(samples, win, predict, preferences.showLastWeek))
  }
  return {
    charts,
    demo,
    locked,
    alwaysOnTop,
    intervalMinutes,
    refreshing,
    resolvedTheme: preferences.theme === 'system' ? (nativeTheme.shouldUseDarkColors ? 'dark' : 'light') : preferences.theme,
    preferences: { ...preferences, visible: effectiveVisible(preferences.visible, extraProviders) },
    providers,
    extraProviders: [{ id: 'glm', name: 'GLM Coding Plan', hasWebsite: Boolean(glmConfig.website) }, ...extraProviders.filter(config => config.visible !== false).map(config => ({ id: config.id, name: config.name, hasWebsite: Boolean(config.website), display: effectiveDisplay(config, displayOverrides) }))],
    extraCharts: Object.fromEntries(extraProviders.filter(config => config.visible !== false && (effectiveDisplay(config, displayOverrides).balance || effectiveDisplay(config, displayOverrides).rate)).map(config => [config.id, (providers[config.id]?.data?.windows || []).map(win => extraHistory.series(config.id, win, preferences.predictRate && preferences.showRecommended)).filter(Boolean)])),
    fetchedAt,
    nextRefreshAt
  }
}

function traySummary() {
  const part = (label, provider, summarize) => {
    if (!provider) return `${label} …`
    if (provider.error && !provider.data) return `${label} 离线`
    const { used, resetAt } = summarize(provider.data)
    const usedText = Number.isFinite(used) ? `${Math.round(used)}%` : '—'
    const resetText = Number.isFinite(resetAt)
      ? `，${QuotaFormat.formatCountdown(resetAt - Date.now())}后重置`
      : ''
    const staleText = provider.error ? '（沿用旧数据）' : ''
    return `${label} ${usedText}${resetText}${staleText}`
  }
  return [
    `${demo ? '演示 · ' : ''}Quota Deck`,
    part('GLM', providers.glm, (data) => ({
      used: data?.tokenWindow?.usedPercent,
      resetAt: data?.tokenWindow?.resetAt
    })),
    part('Codex', providers.codex, (data) => ({
      used: data?.windows?.[0]?.usedPercent,
      resetAt: data?.windows?.[0]?.resetAt
    }))
  ].join(' · ')
}

function publish() {
  if (win && !win.isDestroyed()) win.webContents.send('quota:update', state())
  if (tray) tray.setToolTip(traySummary())
}

// 身份变化、缺失或不一致时先清空旧快照，再恢复当前成员的历史。
async function activateCodexHistory(identity) {
  const identityKey = identity ? JSON.stringify([identity.workspaceId, identity.userId]) : null
  if (!identity || identityKey !== activeCodexAccount) {
    activeCodexAccount = identityKey
    activeHistoryScope = null
    samples = []
    providers.codex = null
    publish()
  }
  if (!identity) {
    historyScopeError = false
    historyIdentityError = true
    return
  }
  historyIdentityError = false
  if (activeHistoryScope) return
  try {
    const scope = await historyScopeStore.forAccount(identity)
    let restored = []
    try {
      const now = Date.now()
      restored = await loadSamples(historyFile, now - HISTORY_MS, now, scope)
      historyReadError = false
    } catch (error) {
      historyReadError = error.code !== 'ENOENT'
    }
    activeHistoryScope = scope
    samples = limitSamples([...restored, ...samples].sort((a, b) => a.t - b.t))
    historyScopeError = false
  } catch {
    // 没有安全分组时仍可显示本次运行的采样，但不写入无法归属的 Codex 历史。
    historyScopeError = true
  }
}

function saveLayout() {
  if (demo || !win || win.isDestroyed()) return
  queueLayoutSave()
}

function queueLayoutSave() {
  const data = { bounds: win.getBounds(), alwaysOnTop, locked, intervalMinutes, preferences }
  saving = saving
    .catch(() => {})
    .then(async () => {
      await fs.mkdir(path.dirname(layoutFile), { recursive: true })
      await fs.writeFile(`${layoutFile}.next`, `${JSON.stringify(data, null, 2)}\n`, 'utf8')
      await fs.rename(`${layoutFile}.next`, layoutFile)
      storageError = false
    })
    .catch(() => {
      storageError = true
    })
}

function scheduleSave() {
  clearTimeout(saveTimer)
  saveTimer = setTimeout(saveLayout, 300)
}

function stopGesture() {
  if (!gesture) return
  gesture = null
  scheduleSave()
}

function setLocked(value) {
  stopGesture()
  locked = Boolean(value)
  scheduleSave()
  publish()
}

function setPreferences(update) {
  preferences = applyPreferencesPatch(preferences, update, extraIds())
  scheduleSave()
  publish()
}

// skipTaskbar 只删除一次任务栏按钮；explorer 重启后任务栏会重新登记可见窗口，
// 定期重申，让托盘成为唯一入口。
function maintainWindowFlags() {
  if (!win || win.isDestroyed()) return
  win.setSkipTaskbar(true)
  // Windows 可能在菜单设置仍开启时清除窗口的原生置顶标志。
  if (process.platform === 'win32' && alwaysOnTop && win.isVisible() && !win.isAlwaysOnTop())
    win.setAlwaysOnTop(true)
}

function show() {
  if (win.isMinimized()) win.restore()
  win.showInactive()
}

function scheduleNextRefresh() {
  clearTimeout(refreshTimer)
  nextRefreshAt = Date.now() + intervalMinutes * 60000
  refreshTimer = setTimeout(() => void refresh(), intervalMinutes * 60000)
  publish()
}

// Resolve credentials for each refresh and discard work superseded by a
// configuration or key change. The transport pins DNS for each request.
function refreshExtraAutomatically(config, transport = requestJson, readCredential = currentCredential, resolve = resolveAddresses) {
  const id = providerId(config)
  const savingThisKey = () => keySaving && keyDialogProvider && providerId(keyDialogProvider) === id
  if (shutdownStarted || savingThisKey() || config.visible === false || !knownConfig(config)) return
  if (manualExtraTests.has(id)) {
    deferredExtraRefreshes.set(id, { config, transport, readCredential, resolve, revision: extraRevisions.get(id) })
    return
  }
  if (id !== 'glm' && (extraConfigError || extraConfigTransition || blockedExtraIds.has(id))) return
  const previous = automaticExtraRefreshes.get(id)
  if (previous?.config === config) return previous.promise
  previous?.controller.abort()
  const job = { config, controller: new AbortController() }
  const revision = extraRevisions.get(id)
  const current = () => !shutdownStarted && !savingThisKey() && !job.controller.signal.aborted &&
    automaticExtraRefreshes.get(id) === job && extraRevisions.get(id) === revision && knownConfig(config) &&
    (id === 'glm' || (!extraConfigTransition && !extraConfigError && !blockedExtraIds.has(id)))
  automaticExtraRefreshes.set(id, job)
  job.promise = (async () => {
    try {
      let credential, source
      try { ({ credential, source } = await readCredential(config)) }
      catch {
        if (current()) { providers[id] = { data: null, error: '无法读取本机保存的 API Key，请检查密钥配置' }; automaticCredentialIdentities.delete(id); extraHistory.clear(id) }
        throw new Error('无法读取本机保存的 API Key，请检查密钥配置')
      }
      if (!current()) return
      if (typeof credential !== 'string' || !/^[\x21-\x7e]{1,4096}$/.test(credential)) {
        automaticCredentialIdentities.delete(id)
        extraHistory.clear(id)
        providers[id] = { data: null, error: '请在右键菜单配置 API Key' }
        publish()
        return
      }
      const identity = approvalIdentity(config, `${source}\0${credential}`).credential
      if (automaticCredentialIdentities.has(id) && automaticCredentialIdentities.get(id) !== identity) {
        providers[id] = { data: null, error: null }
        extraHistory.clear(id)
      }
      automaticCredentialIdentities.set(id, identity)
      const addresses = await resolve(config, { signal: job.controller.signal, allowPrivateForApproval: id !== 'glm' })
      if (!current()) return
      const legacy = process.platform === 'linux' ? null : () => approvalStore.read(id)
      if (!(await networkGuard.check(id, config, addresses, current, legacy)) || !current()) return
      const mapped = mapResponse(config, await transport(config, credential, {
        signal: job.controller.signal, approvedAddresses: addresses, allowPreviouslyApprovedPrivate: id !== 'glm'
      }))
      if (!current()) return
      const data = id === 'glm' ? adaptGlm(mapped) : mapped
      const dataAt = Date.now()
      providers[id] = { data, dataAt, error: null }
      if (id !== 'glm' && (effectiveDisplay(config, displayOverrides).balance || effectiveDisplay(config, displayOverrides).rate)) extraHistory.add(id, data.windows, dataAt, intervalMinutes * 60000)
      if (id === 'glm') await appendHistory([{ timestampMs: dataAt, sampleIntervalMs: intervalMinutes * 60000, provider: id, data }])
      if (current()) publish()
    } catch (error) {
      if (!current()) return
      providers[id] = { data: providers[id]?.data || null, dataAt: providers[id]?.dataAt || null, error: error.message }
      publish()
    } finally {
      if (automaticExtraRefreshes.get(id) === job) automaticExtraRefreshes.delete(id)
      if (extraConfigTransition && !shutdownStarted && id !== 'glm') {
        void extraReloadTail.then(() => {
          const latest = extraProviders.find(item => item.id === id)
          if (latest && !automaticExtraRefreshes.has(id)) void refreshExtraAutomatically(latest)
        })
      }
    }
  })()
  return job.promise
}

// The user explicitly starts a test to accept the currently configured target
// and DNS again, including on platforms without encrypted key storage.
function testExtraConnection(config) {
  const id = providerId(config)
  if (shutdownStarted || manualExtraTests.has(id)) return
  manualExtraTests.add(id)
  return (async () => {
    let candidate = config
    let resolving = false
    let current = () => false
    let shouldRefresh = false
    try {
      if (id !== 'glm') {
        await reloadExtraProviders()
        candidate = extraProviders.find(item => item.id === id)
      }
      if (shutdownStarted || !candidate || !knownConfig(candidate) || candidate.visible === false ||
          keySaving || (id !== 'glm' && (extraConfigError || extraConfigTransition || blockedExtraIds.has(id)))) return
      revokeExtra(id, { persist: false })
      const revision = extraRevisions.get(id)
      current = () => !shutdownStarted && !keySaving && manualExtraTests.has(id) &&
        extraRevisions.get(id) === revision && knownConfig(candidate) &&
        (id === 'glm' || (!extraConfigError && !extraConfigTransition && !blockedExtraIds.has(id)))
      resolving = true
      const addresses = await resolveAddresses(candidate, { allowPrivateForApproval: id !== 'glm' })
      resolving = false
      if (!current() || !(await networkGuard.rebind(id, candidate, addresses, current)) || !current()) return
      shouldRefresh = true
    } catch (error) {
      if (current()) {
        providers[id] = { data: null, error: resolving ? error.message : '无法保存网络绑定，请检查用户数据目录权限' }
        publish()
      }
    } finally {
      manualExtraTests.delete(id)
      const deferred = deferredExtraRefreshes.get(id)
      deferredExtraRefreshes.delete(id)
      if (deferred && deferred.revision === extraRevisions.get(id)) {
        const refreshDeferred = () => {
          const latest = id === 'glm' ? glmConfig : extraProviders.find(item => item.id === id)
          if (!latest || extraRevisions.get(id) !== deferred.revision || requestIdentity(latest) !== requestIdentity(deferred.config)) return
          return refreshExtraAutomatically(latest, deferred.transport, deferred.readCredential, deferred.resolve)
        }
        return id !== 'glm' && extraConfigTransition ? extraReloadTail.then(refreshDeferred) : refreshDeferred()
      }
      if (shouldRefresh) return refreshExtraAutomatically(candidate)
    }
  })()
}

// Extra providers never hold up built-in results or the next scheduled refresh.
// Repeated refreshes share an in-flight request for the same approval; a new
// approval may start immediately, but an older completion cannot replace it.
function refreshExtra(config, transport = requestJson) {
  const id = providerId(config)
  const approval = approvedExtras.get(id)
  if ((id !== 'glm' && blockedExtraIds.has(id)) || config.visible === false || !approval || approval.config !== config || extraRefreshes.get(id)?.approval === approval) return
  const job = { approval }
  const sampleIntervalMs = intervalMinutes * 60000
  extraRefreshes.set(id, job)
  job.promise = (async () => {
    let readyToRequest = false
    try {
      if (verifyCredentials || persistentApprovals) {
        if (persistentApprovals) {
          await waitForRevocation(id)
          await approvalStore.clear(id)
          approvalStorageFailures.delete(id)
        }
        if (shutdownStarted || approvedExtras.get(id) !== approval) return
        let current
        try { current = await currentCredential(config) } catch {
          revokeExtra(id)
          await waitForRevocation(id)
          return
        }
        if (typeof current.credential !== 'string' || approvalIdentity(config, `${current.source}\0${current.credential}`).credential !== approval.identity.credential) {
          revokeExtra(id)
          await waitForRevocation(id)
          return
        }
        if (shutdownStarted || approvedExtras.get(id) !== approval) return
      }
      readyToRequest = true
      const mapped = mapResponse(config, await transport(config, approval.credential, { signal: approval.controller.signal, approvedAddresses: approval.addresses }))
      if (shutdownStarted || approvedExtras.get(id) !== approval) return
      if (persistentApprovals) {
        const saved = await approvalStore.save(id, { version: 1, ...approval.identity, addresses: approval.addresses }, () => !shutdownStarted && approvedExtras.get(id) === approval)
        if (!saved || shutdownStarted || approvedExtras.get(id) !== approval) return
        approvalStorageFailures.delete(id)
      }
      const data = id === 'glm' ? adaptGlm(mapped) : mapped
      const dataAt = Date.now()
      providers[id] = { data, dataAt, error: null }
      if (id !== 'glm' && (effectiveDisplay(config, displayOverrides).balance || effectiveDisplay(config, displayOverrides).rate)) extraHistory.add(id, data.windows, dataAt, sampleIntervalMs)
      if (id === 'glm') await appendHistory([{ timestampMs: dataAt, sampleIntervalMs, provider: id, data }])
      publish()
    } catch (error) {
      if (error.code === 'EXTRA_DNS_CHANGED') {
        approval.dnsChanged = true
        if (!shutdownStarted && approvedExtras.get(id) === approval) revokeExtra(id)
        return
      }
      if (shutdownStarted || approvedExtras.get(id) !== approval) return
      if (persistentApprovals && readyToRequest) {
        try { await approvalStore.save(id, { version: 1, ...approval.identity, addresses: approval.addresses }, () => !shutdownStarted && approvedExtras.get(id) === approval) }
        catch { approvalStorageFailures.add(id) }
      } else if (persistentApprovals) {
        approvalStorageFailures.add(id)
      }
      if (shutdownStarted || approvedExtras.get(id) !== approval) return
      providers[id] = { data: providers[id]?.data || null, dataAt: providers[id]?.dataAt || null, error: error.message }
      publish()
    } finally {
      if (extraRefreshes.get(id) === job) extraRefreshes.delete(id)
    }
  })().catch(() => {})
  return job.promise
}

function appendHistory(records) {
  const lines = records.map(record => JSON.stringify(record)).join('\n') + '\n'
  historySaving = historySaving.catch(() => {}).then(() => fs.appendFile(historyFile, lines, { mode: 0o600, flush: true }))
    .then(() => { historyError = false }).catch(() => { historyError = true })
  return historySaving
}

async function refresh(context) {
  if (refreshing || shutdownStarted) return
  refreshing = true
  const sampleIntervalMs = intervalMinutes * 60000
  publish()
  try {
    if (demo && !smoke) {
      providers = demoQuota()
      fetchedAt = Date.now()
    } else {
      if (!smoke || context?.reloadExtra) await reloadExtraProviders()
      if (shutdownStarted) return
      if (smoke) {
        refreshExtra(glmConfig, context?.glmRequest)
        for (const config of extraProviders) refreshExtra(config, context?.extraRequest)
      } else {
        refreshExtraAutomatically(glmConfig)
        for (const config of extraProviders) refreshExtraAutomatically(config)
      }
      const result = await fetchQuota({ ...(context || buildContext()), onCodexAccount: activateCodexHistory, skipGlm: true })
      const now = Date.now()
      const records = []
      for (const name of ['codex']) {
        const previous = providers[name]
        if (result[name].error) {
          // 查询失败沿用上次成功数据，只在备注里说明，不冒充新数据。
          providers[name] = {
            data: previous?.data || null,
            dataAt: previous?.dataAt || null,
            error: result[name].error
          }
        } else {
          const { data, dataAt } = result[name]
          providers[name] = { data, dataAt, error: null }
          records.push({ timestampMs: dataAt, sampleIntervalMs, provider: name, data,
            ...(name === 'codex' && activeHistoryScope ? { historyScope: activeHistoryScope } : {}) })
        }
      }
      fetchedAt = now
      if (records.length) {
        samples = samples.filter((sample) => sample.t >= now - HISTORY_MS && sample.t <= now)
        for (const record of records) {
          if (record.provider !== 'codex' || activeCodexAccount) samples.push(...samplesFrom(record))
        }
        samples = limitSamples(samples)
        const persistent = records.filter(record => record.provider !== 'codex' || record.historyScope)
        if (persistent.length) {
          await appendHistory(persistent)
        }
      }
    }
    if (process.env.QUOTA_DECK_DEBUG)
      console.log(
        `[refresh] glm=${providers.glm?.error || 'ok'} codex=${providers.codex?.error || 'ok'}`
      )
  } finally {
    refreshing = false
    if (refreshAfterCurrent && !shutdownStarted) {
      refreshAfterCurrent = false
      refreshNow()
    } else scheduleNextRefresh()
  }
}

function refreshNow() {
  clearTimeout(refreshTimer)
  if (refreshing) {
    refreshAfterCurrent = true
    return
  }
  void refresh()
}

function setIntervalMinutes(minutes) {
  if (!INTERVAL_CHOICES.includes(minutes)) return
  intervalMinutes = minutes
  scheduleSave()
  scheduleNextRefresh()
}

function diagnosticsItems() {
  const items = []
  for (const [name, label] of [
    ['glm', 'GLM'],
    ['codex', 'Codex']
  ]) {
    const provider = providers[name]
    if (!provider) continue
    if (provider.error && !(name === 'glm' && QuotaFormat.isGlmKeyError(provider.error))) {
      const text = provider.error.length > 48 ? `${provider.error.slice(0, 48)}…` : provider.error
      items.push({ label: `${label}：${text}`, enabled: false })
    }
  }
  return items
}

// Serialize reloads and never rewrite an existing user file.
function reloadExtraProviders() {
  const transaction = extraReloadTail.then(loadExtraProviders)
  extraReloadTail = transaction.then(() => {}, () => {})
  return transaction
}

async function loadExtraProviders() {
  extraConfigTransition = true
  try {
    const example = require('./extra-example.cjs')
    try {
      await fs.writeFile(extraConfigFile, JSON.stringify({ providers: [], examples: { glm: example } }, null, 2) + '\n', { flag: 'wx', mode: 0o600 })
    } catch (error) { if (error.code !== 'EEXIST') throw error }
    const handle = await fs.open(extraConfigFile, 'r')
    let bytes
    try {
      const stat = await handle.stat()
      if (!stat.isFile() || stat.size > MAX_CONFIG * 20) throw new Error('配置文件过大或不是普通文件')
      bytes = Buffer.alloc(MAX_CONFIG * 20 + 1)
      const { bytesRead } = await handle.read(bytes, 0, bytes.length, 0)
      if (bytesRead > MAX_CONFIG * 20) throw new Error('配置文件过大')
      bytes = bytes.subarray(0, bytesRead)
    } finally { await handle.close() }
    const parsed = JSON.parse(bytes.toString('utf8'))
    const list = Array.isArray(parsed) ? parsed : parsed && Array.isArray(parsed.providers) ? parsed.providers : null
    if (!list || list.length > 20) throw new Error('配置列表无效')
    const validated = list.map(validateConfig)
    if (new Set(validated.map(item => item.id)).size !== validated.length) throw new Error('供应商 ID 重复')
    const duplicates = validated.filter(isUnmodifiedGlmExample)
    duplicateGlmExample = duplicates.length > 0
    const next = validated.filter(config => !isUnmodifiedGlmExample(config))
    const nextById = new Map(next.map(config => [config.id, config]))
    for (const old of extraProviders) {
      const candidate = nextById.get(old.id)
      if (!candidate || requestIdentity(old) !== requestIdentity(candidate)) {
        revokeExtra(old.id)
        await waitForRevocation(old.id)
      }
    }
    const blocked = await extraKeyStore.reconcile(next)
    blockedExtraIds = blocked
    if (duplicates.length) preferences = migrateGlmExamplePreferences(preferences)
    const previous = new Map(extraProviders.map(item => [item.id, item]))
    const result = []
    for (const config of next.filter(config => !blocked.has(config.id))) {
      const old = previous.get(config.id)
      previous.delete(config.id)
      if (old && JSON.stringify(old) === JSON.stringify(config)) { result.push(old); continue }
      if (old && requestIdentity(old) === requestIdentity(config)) {
        const id = config.id
        automaticExtraRefreshes.get(id)?.controller.abort()
        automaticExtraRefreshes.delete(id)
        const approval = approvedExtras.get(id) || suspendedExtras.get(id)
        const revision = (extraRevisions.get(id) || 0) + 1
        extraRevisions.set(id, revision)
        approval?.controller.abort()
        pendingExtras.get(id)?.controller.abort()
        pendingExtras.delete(id)
        approvedExtras.delete(id)
        suspendedExtras.delete(id)
        extraHistory.clear(id)
        if (approval) {
          const replacement = { ...approval, config, controller: new AbortController() }
          if (config.visible !== false) approvedExtras.set(id, replacement)
          else if (!persistentApprovals) suspendedExtras.set(id, replacement)
          if (persistentApprovals) await approvalStore.save(id, { version: 1, ...approval.identity, addresses: approval.addresses }, () => extraRevisions.get(id) === revision && !shutdownStarted)
        }
        providers[id] = { data: null, error: null, needsAuthorization: !approval }
      } else {
        revokeExtra(config.id, { persist: false })
        providers[config.id] = { data: null, error: null, needsAuthorization: true }
      }
      result.push(config)
    }
    for (const [id, old] of previous) {
      revokeExtra(id, { persist: false })
      if (blocked.has(id)) result.push(old)
      else delete providers[id]
    }
    extraProviders = result
    preferences = normalizePreferences(preferences, extraIds())
    extraConfigError = null
    if (persistentApprovals && win && !shutdownStarted) for (const config of extraProviders) {
      if (config.visible !== false && !approvedExtras.has(config.id) && !pendingExtras.has(config.id)) await restoreExtraApproval(config)
    }
    publish()
  } catch (error) {
    // Invalid or unreadable edits revoke every existing authorization. Keep the
    // previous configuration visible so the user can correct the file.
    for (const id of extraIds()) revokeExtra(id)
    extraConfigError = error.code === 'EXTRA_KEY_INVALIDATION_FAILED' ? '无法保存身份变更，配置未生效，请检查用户数据目录权限' : error instanceof SyntaxError ? 'JSON 格式无效' : '读取或校验失败，请检查配置文件'
    publish()
  } finally { extraConfigTransition = false }
}

async function confirmExtraProvider(config, testHooks = {}) {
  const id = providerId(config)
  const messageBox = testHooks.messageBox || (options => dialog.showMessageBox(win, options))
  if (shutdownStarted || ((extraConfigError || extraConfigTransition || blockedExtraIds.has(id)) && id !== 'glm') || config.visible === false || !knownConfig(config)) return
  revokeExtra(id)
  const revision = extraRevisions.get(id)
  let credential
  let source
  try {
    await waitForRevocation(id)
    if (id === 'glm') {
      const result = await loadGlmCredential({ env: testHooks.env || process.env, readStored: testHooks.readStored || glmKeyStore.read,
        readFile: testHooks.readFile || (file => fs.readFile(file, 'utf8')), projectDir: path.resolve(__dirname, '..') })
      credential = result.key; source = result.source
    } else {
      credential = process.env[config.auth.env]
      source = `环境变量 ${config.auth.env}`
      if (!credential) {
        credential = await extraKeyStore.read(config)
        source = '本机加密保存的 API Key'
      }
    }
  } catch {
    if (extraRevisions.get(id) === revision) await messageBox({ type: 'error', message: '无法读取本机保存的 API Key', detail: `请重新配置 API Key，或设置环境变量 ${config.auth.env}。` })
    return
  }
  if (shutdownStarted || (extraConfigTransition && id !== 'glm') || extraRevisions.get(id) !== revision || !knownConfig(config)) return
  if (typeof credential !== 'string' || !/^[\x21-\x7e]{1,4096}$/.test(credential)) {
    await messageBox({ type: 'error', message: '未找到有效的 API Key', detail: `请在右键菜单的额外供应商中配置 API Key，或在启动应用前设置环境变量 ${config.auth.env}。` })
    return
  }
  const fingerprint = createHash('sha256').update(credential).digest('hex').slice(0, 12)
  const approval = { config, credential, identity: approvalIdentity(config, `${source}\0${credential}`), controller: new AbortController() }
  const sampleIntervalMs = intervalMinutes * 60000
  pendingExtras.set(id, approval)
  try {
    const data = await connectExtra(config, credential, async ({ domain, header, addresses }) => {
      approval.addresses = addresses
      const answer = await messageBox({
        type: 'warning', buttons: ['取消', '允许并测试连接'], defaultId: 0, cancelId: 0,
        message: `允许 ${id === 'glm' ? 'GLM Coding Plan' : config.name} 查询额度？`,
        detail: `请求域名：${domain}\n解析的 IPv4 地址：${addresses.join(', ')}${addresses.some(privateV4) ? '\n包含私有网络地址，请确认该服务及网络可信。' : ''}\nAPI Key 来源：${source}（SHA-256 指纹 ${fingerprint}）\nAPI Key 将放入 ${header} 请求头。${process.platform === 'linux' ? '当前平台只在本次运行保留授权，重启后需要重新授权。' : '授权会加密保存，重启后仍会向确认过的地址发送请求；请求目标、密钥或地址发生变化须重新授权。'}`
      })
      return answer.response === 1 && (id === 'glm' || !extraConfigTransition) && pendingExtras.get(id) === approval && knownConfig(config)
    }, testHooks.transport, { signal: approval.controller.signal, ...(testHooks.resolve4 ? { resolve4: testHooks.resolve4 } : smoke ? { resolve4: async () => ['8.8.8.8'] } : {}) })
    if (pendingExtras.get(id) !== approval) return
    if (!data) { revokeExtra(id); return }
    if (persistentApprovals) {
      const saved = await approvalStore.save(id, { version: 1, ...approval.identity, addresses: approval.addresses }, () => !shutdownStarted && pendingExtras.get(id) === approval && knownConfig(config))
      if (!saved || pendingExtras.get(id) !== approval) return
    }
    pendingExtras.delete(id)
    approvedExtras.set(id, approval)
    const displayData = id === 'glm' ? adaptGlm(data) : data
    const dataAt = Date.now()
    providers[id] = { data: displayData, dataAt, error: null }
    if (id !== 'glm' && (effectiveDisplay(config, displayOverrides).balance || effectiveDisplay(config, displayOverrides).rate)) extraHistory.add(id, displayData.windows, dataAt, sampleIntervalMs)
    if (id === 'glm') await appendHistory([{ timestampMs: dataAt, sampleIntervalMs, provider: id, data: displayData }])
    publish()
    await messageBox({ type: 'info', message: '连接和映射测试成功' })
  } catch (error) {
    if (pendingExtras.get(id) !== approval) return
    revokeExtra(id)
    providers[id] = { data: null, error: error.message }
    publish()
    await messageBox({ type: 'error', message: '连接或映射测试失败', detail: error.message })
  }
}

function restoreExtraApproval(config) {
  const job = performRestoreExtraApproval(config)
  approvalRestores.add(job)
  void job.finally(() => approvalRestores.delete(job)).catch(() => {})
  return job
}
async function performRestoreExtraApproval(config) {
  const id = providerId(config)
  const revision = extraRevisions.get(id)
  const securityRevision = extraSecurityRevisions.get(id)
  if (config.visible === false || (id !== 'glm' && (extraConfigError || blockedExtraIds.has(id)))) return
  let record
  let installed = false
  try {
    await waitForRevocation(id)
    record = await approvalStore.consume(id)
    if (!record || shutdownStarted || !knownConfig(config) || extraRevisions.get(id) !== revision) return
    const { credential, source } = await currentCredential(config)
    if (typeof credential !== 'string' || !/^[\x21-\x7e]{1,4096}$/.test(credential)) return
    const identity = approvalIdentity(config, `${source}\0${credential}`)
    if (identity.config !== record.config || identity.credential !== record.credential || shutdownStarted || !knownConfig(config) || extraRevisions.get(id) !== revision) return
    approvedExtras.set(id, { config, credential, identity, addresses: record.addresses, controller: new AbortController() })
    installed = true
  } catch {
    providers[id] = { data: null, error: '无法恢复已保存授权，请重新授权', needsAuthorization: true }
  } finally {
    // If a normal exit interrupts the initial read, preserve the consumed
    // record; the next startup still checks identity and DNS before sending.
    const latest = id === 'glm' ? glmConfig : extraProviders.find(item => item.id === id)
    const presentationChanged = extraRevisions.get(id) !== revision && latest && requestIdentity(latest) === record?.config
    if (record && !installed && extraSecurityRevisions.get(id) === securityRevision && (shutdownStarted || presentationChanged)) await approvalStore.save(id, record)
  }
}

function toggleProviderVisibility(id) {
  const current = preferences.visible
  const shown = effectiveVisible(current, extraProviders)
  if (shown.includes(id) && !current.includes(id)) return
  const next = current.includes(id) ? current.filter(item => item !== id) : [...current, id]
  if (!next.some(item => !extraProviders.some(config => config.id === item && config.visible === false))) return
  setPreferences({ visible: next })
}

function hasWeekView(config) {
  const units = { ms: 1, seconds: 1000, minutes: 60000, hours: 3600000, days: 86400000 }
  return config.slots.some(slot => slot.period && slot.period.value * units[slot.period.unit] === 7 * 86400000)
}

async function updateExtraDisplay(id, key, value) {
  if (!displaySettingsReady || shutdownStarted) return
  try {
    displayOverrides = await displayStore.update(id, key, value)
    displaySettingsError = false
    publish()
  } catch {
    displaySettingsError = true
    await dialog.showMessageBox(win, { type: 'error', message: '无法保存额外供应商视图设置', detail: '请检查用户目录权限；若设置文件被外部更改，请重新打开应用后再试。' })
  }
}

function menu() {
  return Menu.buildFromTemplate([
    ...(demo ? [{ label: '演示数据（不读取真实配额）', enabled: false }] : []),
    { label: '立即刷新', click: refreshNow },
    {
      label: '刷新间隔',
      submenu: INTERVAL_CHOICES.map((minutes) => ({
        label: `${minutes} 分钟`,
        type: 'radio',
        checked: intervalMinutes === minutes,
        click: () => setIntervalMinutes(minutes)
      }))
    },
    { type: 'separator' },
    {
      label: '显示供应商',
      submenu: [...PROVIDER_IDS, ...extraIds()].map((id) => ({
        label: PROVIDER_LABELS[id] || extraProviders.find(config => config.id === id)?.name,
        type: 'checkbox',
        checked: effectiveVisible(preferences.visible, extraProviders).includes(id),
        enabled: !extraProviders.some(config => config.id === id && config.visible === false),
        click: () => toggleProviderVisibility(id)
      }))
    },
    {
      label: 'Codex', submenu: [
        { label: '显示', type: 'checkbox', checked: effectiveVisible(preferences.visible, extraProviders).includes('codex'), click: () => toggleProviderVisibility('codex') },
        { label: '按天显示', type: 'checkbox', checked: preferences.codexDaily, click: () => setPreferences({ codexDaily: !preferences.codexDaily }) },
        { label: '显示上周用量', type: 'checkbox', checked: preferences.showLastWeek, click: () => setPreferences({ showLastWeek: !preferences.showLastWeek }) }
      ]
    },
    ...(!demo || smoke ? [{ label: '额外供应商', submenu: [{ label: '打开配置文件', click: async () => { const error = await shell.openPath(extraConfigFile); if (error) await dialog.showMessageBox(win, { type: 'error', message: '无法打开配置文件', detail: '请检查文件关联和用户目录权限。' }) } }, ...[glmConfig, ...extraProviders].map(config => ({ label: config === glmConfig ? 'GLM Coding Plan' : config.name, submenu: [
      ...(config !== glmConfig && blockedExtraIds.has(config.id) ? [{ label: '密钥绑定无法读取，配置未生效，请检查用户目录后刷新', enabled: false }] : []),
      { label: '配置 API', enabled: config === glmConfig || !blockedExtraIds.has(config.id), click: () => void openGlmKeyDialog(config) },
      { label: '测试连接', enabled: config.visible !== false && (config === glmConfig || !blockedExtraIds.has(config.id)), click: () => void testExtraConnection(config) },
      ...(config === glmConfig ? [] : [
        { type: 'separator' },
        ...[['daily', '按天分隔'], ['balance', '余额线'], ['rate', '消耗线']].map(([key, label]) => ({
          label, type: 'checkbox', checked: effectiveDisplay(config, displayOverrides)[key],
          enabled: displaySettingsReady && (key !== 'daily' || hasWeekView(config)),
          click: () => void updateExtraDisplay(config.id, key, !effectiveDisplay(config, displayOverrides)[key])
        })),
        { label: '恢复视图默认设置', enabled: displaySettingsReady && Object.hasOwn(displayOverrides, config.id), click: () => void updateExtraDisplay(config.id, null) }
      ])
    ] }))] }] : []),
    { type: 'separator' },
    { label: '外观和显示', submenu: [
    {
      label: '主题',
      submenu: Object.entries(THEMES).map(([id, label]) => ({
        label,
        type: 'radio',
        checked: preferences.theme === id,
        click: () => setPreferences({ theme: id })
      }))
    },
    {
      label: '字号',
      submenu: Object.entries(FONT_SIZES).map(([size, value]) => ({
        label: `${value.label}（${value.px}px）`,
        type: 'radio',
        checked: preferences.fontSize === size,
        click: () => setPreferences({ fontSize: size })
      }))
    },
    {
      label: '卡片不透明度',
      submenu: Object.entries(CARD_OPACITIES).map(([id, value]) => ({
        label: `${value.label}（${Math.round(value.alpha * 100)}%）`,
        type: 'radio',
        checked: preferences.cardOpacity === id,
        click: () => setPreferences({ cardOpacity: id })
      }))
    },
    ] },
    ...[
      ['balanceChart', '余额趋势图', 'showForecast', '显示预测线'],
      ['rateChart', '消耗速率图', 'showRecommended', '显示推荐速率线']
    ].map(([key, label, lineKey, lineLabel]) => ({
      label,
      submenu: [
        ...Object.entries(CHART_HEIGHTS).map(([height, text]) => ({
          label: text,
          type: 'radio',
          checked: preferences[key] === height,
          click: () => setPreferences({ [key]: height })
        })),
        { type: 'separator' },
        {
          label: lineLabel,
          type: 'checkbox',
          checked: preferences[lineKey],
          click: () => setPreferences({ [lineKey]: !preferences[lineKey] })
        },
        ...(key === 'rateChart' ? [{
          label: '预测速率线',
          type: 'checkbox',
          enabled: preferences.showRecommended,
          checked: preferences.predictRate,
          click: () => setPreferences({ predictRate: !preferences.predictRate })
        }, {
          label: '每日消耗量',
          submenu: Object.entries(DAILY_USAGE_MODES).map(([mode, label]) => ({
            label,
            type: 'radio',
            checked: preferences.dailyUsageMode === mode,
            click: () => setPreferences({ dailyUsageMode: mode })
          }))
        }, {
          label: '对数坐标',
          type: 'checkbox',
          checked: preferences.rateLogScale,
          click: () => setPreferences({ rateLogScale: !preferences.rateLogScale })
        }] : [])
      ]
    })),
    { label: '窗口', submenu: [
    {
      label: '锁定位置和大小',
      type: 'checkbox',
      checked: locked,
      click: () => {
        show()
        setLocked(!locked)
      }
    },
    {
      label: '始终置顶',
      type: 'checkbox',
      checked: alwaysOnTop,
      click: () => {
        alwaysOnTop = !alwaysOnTop
        win.setAlwaysOnTop(alwaysOnTop)
        scheduleSave()
        publish()
      }
    },
    {
      label: '恢复默认布局',
      click: () => {
        win.setBounds(restoreBounds(null, [screen.getPrimaryDisplay().workArea]))
        show()
        setLocked(false)
        scheduleSave()
      }
    },
    ] },
    ...(extraConfigError ? [{ label: `额外供应商配置：${extraConfigError}`, enabled: false }] : []),
    ...(blockedExtraIds.size ? [{ label: '部分额外供应商的密钥绑定无法读取，相关配置未生效，请检查用户数据目录', enabled: false }] : []),
    ...diagnosticsItems(),
    ...(historyReadError ? [{ label: '额度历史读取失败', enabled: false }] : []),
    ...(historyIdentityError ? [{ label: '无法确认 Codex 成员与工作区，历史和旧快照已停用', enabled: false }] : []),
    ...(historyScopeError ? [{ label: '无法安全隔离 Codex 历史，仅保留本次运行的采样', enabled: false }] : []),
    ...(historyError ? [{ label: '额度历史写入失败，请检查磁盘空间和用户目录权限', enabled: false }] : []),
    ...(displaySettingsError ? [{ label: '额外供应商视图设置读取或保存失败', enabled: false }] : []),
    ...(approvalStorageFailures.size ? [{ label: '供应商授权保存失败，请检查目录权限并重试撤销', enabled: false }] : []),
    ...(storageError ? [{ label: '布局保存失败，请检查用户目录权限', enabled: false }] : []),
    { type: 'separator' },
    {
      label: '隐藏窗口',
      click: () => {
        stopGesture()
        win.hide()
      }
    },
    { label: '退出', click: () => app.quit() }
  ])
}

function fromWindow(event) {
  return (
    win &&
    !win.isDestroyed() &&
    event.sender === win.webContents &&
    event.senderFrame?.url === pathToFileURL(path.join(__dirname, 'index.html')).href
  )
}

function fromKeyDialog(event) {
  return keyDialog && !keyDialog.isDestroyed() &&
    event.sender === keyDialog.webContents && event.senderFrame === keyDialog.webContents.mainFrame &&
    event.senderFrame?.url === keyDialogUrl
}

async function openGlmKeyDialog(extraConfig = null) {
  if ((demo && !smoke) || !win || win.isDestroyed()) return
  if (keyDialog && !keyDialog.isDestroyed()) {
    if (!smoke) keyDialog.focus()
    return
  }
  if (!smoke && !win.isVisible()) show()
  const activeTheme = preferences.theme === 'system' ? (nativeTheme.shouldUseDarkColors ? 'dark' : 'light') : preferences.theme
  const dialog = new BrowserWindow({
    icon: appIconPath,
    parent: win,
    modal: true,
    show: false,
    width: 400,
    height: 245,
    useContentSize: true,
    resizable: false,
    autoHideMenuBar: true,
    skipTaskbar: true,
    backgroundColor: activeTheme === 'light' ? '#f9fafc' : '#111215',
    webPreferences: {
      preload: path.join(__dirname, 'glm-key-preload.cjs'),
      contextIsolation: true,
      sandbox: true,
      nodeIntegration: false,
      devTools: false,
      session: session.fromPartition('glm-key-dialog')
    }
  })
  keyDialog = dialog
  keyDialogProvider = extraConfig
  const query = { theme: activeTheme, ...(extraConfig ? { extra: '1' } : {}) }
  const url = pathToFileURL(keyDialogFile)
  url.searchParams.set('theme', query.theme)
  if (extraConfig) url.searchParams.set('extra', '1')
  keyDialogUrl = url.href
  dialog.setMenu(null)
  dialog.webContents.setWindowOpenHandler(() => ({ action: 'deny' }))
  dialog.webContents.on('will-navigate', (event) => event.preventDefault())
  dialog.webContents.session.setPermissionRequestHandler((_contents, _permission, decide) => decide(false))
  dialog.on('closed', () => {
    const config = keyDialogAutoConnect
    keyDialog = null; keyDialogProvider = null; keyDialogAutoConnect = null
    if (config && !smoke) void refreshExtraAutomatically(config)
    else if (config && smokeAutoConnectHooks) void confirmExtraProvider(config, smokeAutoConnectHooks)
  })
  try {
    await dialog.loadFile(keyDialogFile, { query })
    if (!smoke && !dialog.isDestroyed()) dialog.show()
  } catch {
    if (!dialog.isDestroyed()) dialog.destroy()
  }
}

// IPC 推送与渲染进程处理是异步的：探针在页面内轮询等待目标状态。
function probeWhen(conditionSource) {
  return win.webContents.executeJavaScript(
    `new Promise((resolve, reject) => {
      const condition = ${conditionSource}
      const started = Date.now()
      const check = () => {
        const probe = window.quotaDeckProbe()
        if (probe && condition(probe)) resolve(probe)
        else if (Date.now() - started > 5000)
          reject(new Error('smoke probe timeout: ' + ${JSON.stringify(conditionSource)} + ' :: ' + JSON.stringify(probe)))
        else setTimeout(check, 50)
      }
      check()
    })`
  )
}

async function captureSmokeOutput(suffix = '') {
  const output = process.env.QUOTA_DECK_SMOKE_OUTPUT
  if (!output) return
  const file = suffix ? output.replace(/\.png$/, `-${suffix}.png`) : output
  // 隐藏窗口不主动出帧，capturePage 可能返回上一次提交的画面（例如主题切换前的旧样子）：
  // 先请求重绘并等渲染进程跑过帧，再丢弃第一张取第二张。
  win.webContents.invalidate()
  await Promise.race([
    win.webContents.executeJavaScript(
      'new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)))'
    ),
    new Promise((resolve) => setTimeout(resolve, 500))
  ])
  // 隐藏窗口的合成表面需要一点时间才可回读：首次 capturePage 可能抛
  // UnknownVizError 或返回空图，短暂重试等待，全程不显示窗口。
  let image = null
  for (let attempt = 0; attempt < 15; attempt++) {
    try {
      // 第一张可能还是重绘前的画面，丢弃。
      await win.capturePage()
      const candidate = await win.capturePage()
      if (!candidate.isEmpty()) {
        image = candidate
        break
      }
    } catch {
      // surface 尚未就绪，继续等待。
    }
    await new Promise((resolve) => setTimeout(resolve, 200))
  }
  if (image) {
    await fs.mkdir(path.dirname(file), { recursive: true })
    await fs.writeFile(file, image.toPNG())
  } else console.error('smoke capture unavailable')
}

async function runDragSmoke() {
  const contents = win.webContents
  const query = (source) => contents.executeJavaScript(source)
  const debuggerClient = contents.debugger
  const mouse = (type, point, buttons) =>
    debuggerClient.sendCommand('Input.dispatchMouseEvent', {
      type,
      ...point,
      buttons,
      ...(type !== 'mouseMoved' ? { button: 'left', clickCount: 1 } : {})
    })
  const center = (selector) =>
    query(`(() => {
      const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect()
      return { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) }
    })()`)
  const aboveMiddle = async (provider) => {
    const { x, y } = await center(`[data-provider="${provider}"]`)
    return { x, y: y - 6 }
  }
  // 拖动不依赖时序：按下、移动、松手各发一次合成鼠标事件即可。
  const press = async (point) => {
    await mouse('mouseMoved', point, 0)
    await mouse('mousePressed', point, 1)
  }
  const pull = async (point) => {
    await mouse('mouseMoved', point, 1)
    await mouse('mouseReleased', point, 0)
  }
  debuggerClient.attach('1.3')
  try {
    const collapsed = { glm: true, codex: true }
    setPreferences({ visible: PROVIDER_IDS, order: PROVIDER_IDS, collapsed })
    await probeWhen('p => p.dom.glmCollapsed && p.dom.cardOrder.join() === "glm,codex"')
    await press(await center('[data-provider="codex"] .grip'))
    // 回归：指针捕获在按键仍按着时也可能丢失，丢失本身不能结束拖动。
    // 鼠标的 pointerId 恒为 1；直接向容器派发一次 lostpointercapture。
    await query(
      `document.querySelector('#cards').dispatchEvent(new PointerEvent('lostpointercapture', { pointerId: 1 }))`
    )
    assert.equal(
      await query('!!document.querySelector(".dragging")'),
      true,
      'losing pointer capture must not end the drag'
    )
    await pull(await aboveMiddle('glm'))
    await probeWhen('p => p.order.join() === "codex,glm" && p.dom.cardOrder.join() === "codex,glm"')

    const title = await center('[data-provider="glm"] .card-head')
    const target = { x: title.x - 28, y: title.y }
    await press(title)
    await mouse('mouseMoved', target, 1)
    assert.equal(await query('document.body.classList.contains("gesture-active")'), true)
    await query('window.quotaDeck.state()')
    assert.ok(gesture && !gesture.edge, 'unlocked header starts a window move, not resize')
    await mouse('mouseReleased', target, 0)
    assert.ok(
      (await query('window.quotaDeck.state()')).preferences.collapsed.glm,
      'releasing a header drag does not expand the card'
    )
    assert.equal(gesture, null, 'releasing the header drag ends the window gesture')
    await press(title)
    await pull({ x: title.x + 2, y: title.y })
    await probeWhen('p => !p.collapsed.glm && !p.dom.glmCollapsed')
    setPreferences({ collapsed })
    await probeWhen('p => p.dom.glmCollapsed')

    setLocked(true)
    await probeWhen('p => p.locked')
    await press(title)
    await mouse('mouseMoved', target, 1)
    await query('window.quotaDeck.state()')
    assert.equal(gesture, null, 'locked header cannot start a window move')
    await mouse('mouseReleased', { x: target.x, y: target.y + 22 }, 0)
    await press(title)
    await mouse('mouseReleased', title, 0)
    await probeWhen('p => !p.collapsed.glm && !p.dom.glmCollapsed')
  } finally {
    debuggerClient.detach()
  }
}

async function runSmoke() {
  const fixtureKey = 'fictional-glm-key.fixture'
  await reloadExtraProviders()
  const initialConfig = JSON.parse(await fs.readFile(extraConfigFile, 'utf8'))
  assert.deepEqual(initialConfig.providers, [])
  assert.equal(initialConfig.examples.glm.id, 'glm-json')
  assert.deepEqual(extraProviders, [], 'example must remain inactive')
  const duplicateFile = JSON.stringify({ providers: [glmConfig] })
  await fs.writeFile(extraConfigFile, duplicateFile)
  await reloadExtraProviders()
  assert.deepEqual(extraProviders, [], 'shipped GLM JSON does not create a duplicate card')
  assert.equal(await fs.readFile(extraConfigFile, 'utf8'), duplicateFile, 'deduplication does not rewrite the configuration')
  await fs.writeFile(extraConfigFile, JSON.stringify(initialConfig))
  await reloadExtraProviders()
  const items = menu().items
  assert.equal(items.some(item => item.label === '配置 GLM API Key'), false)
  const glmMenu = items.find(item => item.label === '额外供应商').submenu.items.find(item => item.label === 'GLM Coding Plan')
  assert.ok(glmMenu.submenu.items.some(item => item.label === '配置 API'))
  await openGlmKeyDialog(glmConfig)
  assert.ok(keyDialog, 'GLM settings dialog loads')
  assert.equal(await keyDialog.webContents.executeJavaScript('document.querySelector("#key").value'), '')
  const invalidKey = await keyDialog.webContents.executeJavaScript('window.glmKeyDialog.save("not valid")')
  assert.equal(invalidKey.ok, false)
  assert.equal(await glmKeyStore.read(), '')
  const submitAndClose = async (value) => {
    const dialog = keyDialog
    const closed = new Promise((resolve) => dialog.once('closed', resolve))
    await dialog.webContents.executeJavaScript(`(() => {
      document.querySelector('#key').value = ${JSON.stringify(value)}
      document.querySelector('#key-form').requestSubmit()
    })()`)
    let timer
    try {
      await Promise.race([closed, new Promise((_, reject) => {
        timer = setTimeout(async () => {
          const message = dialog.isDestroyed() ? '' : await dialog.webContents.executeJavaScript('document.querySelector("#key-error").textContent').catch(() => '')
          reject(new Error(`Key dialog did not close: ${message || 'timeout'}`))
        }, 6000)
      })])
    } finally { clearTimeout(timer) }
  }
  if (process.platform === 'linux') {
    const rejected = await keyDialog.webContents.executeJavaScript(
      `window.glmKeyDialog.save(${JSON.stringify(fixtureKey)})`
    )
    assert.equal(rejected.ok, false)
    assert.match(rejected.error, /GLM_API_KEY/)
    const closed = new Promise(resolve => keyDialog.once('closed', resolve))
    await keyDialog.webContents.executeJavaScript('window.glmKeyDialog.cancel()')
    await closed
    assert.equal(await glmKeyStore.read(), '')
  } else {
    await submitAndClose(fixtureKey)
    assert.equal(await glmKeyStore.read(), fixtureKey)
    const encrypted = await fs.readFile(path.join(app.getPath('userData'), 'glm-key.enc'))
    assert.equal(encrypted.includes(fixtureKey), false)
    await openGlmKeyDialog(glmConfig)
    assert.equal(await keyDialog.webContents.executeJavaScript('document.querySelector("#key").value'), '')
    await submitAndClose('')
    assert.equal(await glmKeyStore.read(), '')
  }
  providers.glm = null

  const glmSample = {
    success: true,
    data: {
      level: 'lite',
      limits: [
        { type: 'TIME_LIMIT', usage: 100, currentValue: 12, remaining: 88 },
        { type: 'TOKENS_LIMIT', percentage: 47, nextResetTime: Date.now() + 3600 * 1000 }
      ]
    }
  }
  // A legacy example key has no authenticated provenance and is never read for GLM.
  const customGlm = structuredClone(glmConfig)
  customGlm.success.truthy = false
  const customFile = JSON.stringify({ providers: [customGlm] })
  let keyReads = 0
  let exampleRequests = 0
  const noUserData = {
    env: {}, readStored: async () => '', readExtra: async () => { keyReads++; return fixtureKey },
    readFile: async () => { throw new Error('missing synthetic env') },
    messageBox: async () => ({ response: 1 }),
    transport: async () => { exampleRequests++; return glmSample }
  }
  for (const file of [duplicateFile, customFile, JSON.stringify(initialConfig)]) {
    await fs.writeFile(extraConfigFile, file)
    await reloadExtraProviders()
    await confirmExtraProvider(glmConfig, noUserData)
    assert.equal(keyReads, 0, 'example key is never read for built-in GLM')
    assert.equal(exampleRequests, 0, 'unattributed key cannot authorize a request')
    assert.equal(await fs.readFile(extraConfigFile, 'utf8'), file)
  }
  await fs.writeFile(extraConfigFile, customFile)
  await reloadExtraProviders()
  assert.deepEqual(extraProviders[0], customGlm, 'custom configuration is retained exactly')
  preferences = normalizePreferences({ visible: ['glm-json'], order: ['glm-json', 'glm', 'codex'], collapsed: { 'glm-json': true } }, ['glm-json'])
  const customPreferences = structuredClone(preferences)
  await reloadExtraProviders()
  assert.deepEqual(preferences, customPreferences, 'custom example preferences are not migrated')
  await fs.writeFile(extraConfigFile, JSON.stringify(initialConfig))
  await reloadExtraProviders()
  preferences = normalizePreferences(null)

  const base = Date.now()
  const day = 86400 * 1000
  const codexSample = {
    plan_type: 'prolite',
    rate_limit: {
      primary_window: { used_percent: 28, reset_at: Math.floor(base / 1000) + 3 * 86400 }
    },
    rate_limit_reset_credits: { available_count: 2 }
  }
  const fixtureAccount = 'fictional-shared-workspace'
  const fixtureAccessToken = 'fictional-access-token-not-for-display'
  let fixtureMember = 'fictional-member-a'
  let fixtureRevision = 0
  const fixtureIdToken = () => 'header.' + Buffer.from(JSON.stringify({
    'https://api.openai.com/auth': { chatgpt_account_id: fixtureAccount, chatgpt_user_id: fixtureMember },
    nonce: fixtureRevision
  })).toString('base64url') + '.signature'
  const stubContext = {
    fetch: async (url) => ({
      ok: true,
      status: 200,
      json: async () => {
        const text = String(url)
        if (text.includes('bigmodel')) return glmSample
        if (text.endsWith('/rate-limit-reset-credits')) {
          return {
            credits: [
              { status: 'available', expires_at: new Date(base + 26 * 3600 * 1000).toISOString() },
              { status: 'available', expires_at: new Date(base + 9 * day).toISOString() }
            ]
          }
        }
        return codexSample
      }
    }),
    readFile: async (file) => {
      if (path.basename(file) === 'auth.json')
        return JSON.stringify({ tokens: {
          access_token: fixtureAccessToken, account_id: fixtureAccount,
          id_token: fixtureMember ? fixtureIdToken() : ''
        } })
      const error = new Error('ENOENT')
      error.code = 'ENOENT'
      throw error
    },
    env: { GLM_API_KEY: 'stub' },
    home: os.homedir(),
    projectDir: path.resolve(__dirname, '..'),
    sleep: async () => {},
    timeoutMs: 1000,
    attempts: 1,
    glmRequest: async () => glmSample
  }
  let glmRequests = 0
  await refreshExtra(glmConfig, async () => { glmRequests++; return glmSample })
  assert.equal(glmRequests, 0, 'GLM is not queried before authorization')
  process.env.GLM_API_KEY = fixtureKey
  const glmHooks = { messageBox: async () => ({ response: 0 }), transport: async () => { glmRequests++; return glmSample } }
  await confirmExtraProvider(glmConfig, glmHooks)
  assert.equal(glmRequests, 0, 'GLM cancellation never sends an API key')
  assert.equal(providers.glm.needsAuthorization, true)
  await confirmExtraProvider(glmConfig, { ...glmHooks, messageBox: async () => ({ response: 1 }) })
  assert.equal(glmRequests, 1, 'GLM sends only after confirmation')
  assert.equal(providers.glm.data.tokenWindow.usedPercent, 47)
  assert.equal(JSON.stringify(state()).includes(fixtureKey), false)
  delete process.env.GLM_API_KEY
  const refreshWithGlm = async context => { await refresh(context); await extraRefreshes.get('glm')?.promise; await historySaving }
  const failures = []
  const expect = (label, actual, wanted) => {
    if (actual !== wanted) failures.push(`${label}: expected ${wanted}, got ${actual}`)
  }
  await refreshWithGlm(stubContext)
  const probe = await probeWhen('p => p.glm.used !== null && p.codex.used !== null')
  expect('demo flag', probe.demo, true)
  expect('locked flag', probe.locked, false)
  expect('interval', probe.intervalMinutes, DEFAULT_INTERVAL)
  expect('font size', probe.fontSize, 'medium')
  expect('show mcp default', probe.showMcp, false)
  expect('card opacity default', probe.cardOpacity, 'medium')
  expect('default order', JSON.stringify(probe.order), JSON.stringify(PROVIDER_IDS))
  expect('default theme', probe.theme, 'dark')
  const chartData = providers.codex.data
  for (let minutesAgo = 165; minutesAgo >= 90; minutesAgo -= 5) {
    samples.push(...samplesFrom({ provider: 'codex', data: chartData, timestampMs: base - minutesAgo * 60000 }))
  }
  for (let minutesAgo = 70; minutesAgo >= 5; minutesAgo -= 5) {
    samples.push(...samplesFrom({ provider: 'codex', data: chartData, timestampMs: base - minutesAgo * 60000 }))
  }
  const chartMenu = label => menu().items.find(item => item.label === label).submenu.items
  for (const label of ['余额趋势图', '消耗速率图']) {
    assert.deepEqual(chartMenu(label).slice(0, 4).map(item => item.label), ['高', '中', '低', '关闭'])
  }
  chartMenu('余额趋势图')[1].click()
  chartMenu('消耗速率图')[0].click()
  await probeWhen(`p => document.querySelector('.history-chart[data-kind="balance"][data-height="medium"] .chart-area + .chart-line')?.getAttribute('d').includes('C') &&
    document.querySelector('.history-chart[data-kind="rate"][data-height="high"] .chart-area + .chart-line')?.getAttribute('d').includes('C')`)
  await probeWhen(`p => document.querySelector('[data-kind="balance"] .chart-start') &&
    document.querySelector('[data-kind="balance"] .chart-gap-area + .chart-gap-line') &&
    document.querySelector('[data-kind="rate"] .chart-gap-edge')?.getAttribute('d').split('M').length === 3 &&
    !document.querySelector('[data-kind="rate"] .chart-gap-area, [data-kind="rate"] .chart-start')`)
  const alignedMarkers = await win.webContents.executeJavaScript(`(() => {
    const w = document.querySelector('[data-provider="codex"] .window')
    const bar = w.querySelector('.bar-expected').getBoundingClientRect()
    return [...w.querySelectorAll('.chart-plot')].map(plot => {
      const line = getComputedStyle(plot, '::after')
      const right = plot.getBoundingClientRect().left + parseFloat(line.width)
      const svg = plot.querySelector('svg')
      const last = plot.querySelector('.chart-line')
      const lastY = last.getPointAtLength(last.getTotalLength()).y
      const height = svg.getBoundingClientRect().height
      const baseline = height * 0.97
      return Math.abs(right - bar.right) < 1 && line.borderRightWidth === '2px' &&
        Math.abs(parseFloat(line.top) - height * lastY / 100) < 1 &&
        Math.abs(parseFloat(line.top) + parseFloat(line.height) - baseline) < 1 &&
        Number(line.opacity) === 0.45
    })
  })()`)
  assert.deepEqual(alignedMarkers, [true, true], 'both chart time markers align with the quota bar')
  chartMenu('消耗速率图').find(item => item.label === '显示推荐速率线').click()
  await probeWhen(`p => prefs().showRecommended === false`)
  const scaleWithoutGuide = await win.webContents.executeJavaScript(`(() => {
    const now = Date.now()
    const chart = historyChart('rate', 'high', {
      start: now - 3600000, end: now + 60000, balance: [[[now, 50]]], rate: [[[now, 1]]]
    })
    return [chart.querySelector('svg').getAttribute('aria-label'), Boolean(chart.querySelector('.chart-recommended'))]
  })()`)
  assert.deepEqual(scaleWithoutGuide, ['消耗，0–1 % / h', false], 'a hidden recommendation does not change the rate scale')
  const dailyItems = () => chartMenu('消耗速率图').find(item => item.label === '每日消耗量').submenu.items
  assert.deepEqual(dailyItems().map(item => item.label), ['关闭', '开启（%）', '开启（% / h）'])
  dailyItems()[1].click()
  await probeWhen(`p => document.querySelector('[data-kind="rate"] .chart-daily-bar') &&
    !document.querySelector('[data-kind="balance"] .chart-daily-bar')`)
  assert.equal(await win.webContents.executeJavaScript(`(() => {
    const series = state.charts.find(chart => chart.balance.some(run => run.length > 1))
    const extra = windowBlock({ label: 'Extra', usedPercent: 30 }, Date.now(),
      { series, chartKinds: { rate: true, balance: true } })
    return Boolean(extra.querySelector('[data-kind="rate"]')) && !extra.querySelector('.chart-daily-bar')
  })()`), true, 'Codex daily mode does not change extra provider rate charts')
  dailyItems()[2].click()
  await probeWhen(`p => document.querySelector('.chart-daily-bar')?.dataset.tooltip.includes('% / h')`)
  dailyItems()[0].click()
  await probeWhen(`p => !document.querySelector('.chart-daily-bar')`)
  const lastWeekItem = () => menu().items.find(item => item.label === 'Codex').submenu.items.find(item => item.label === '显示上周用量')
  lastWeekItem().click()
  await probeWhen(`p => {
    const window = document.querySelector('[data-provider="codex"] .window-last-week')
    return window?.querySelectorAll('.history-chart').length === 2 &&
      window.querySelector('.bar-days') && !window.querySelector('.bar-expected, .bar-fill, .chart-recommended')
  }`)
  const chartPrefs = { balanceChart: preferences.balanceChart, rateChart: preferences.rateChart }
  setPreferences({ balanceChart: 'off', rateChart: 'off' })
  await probeWhen(`p => {
    const section = document.querySelector('[data-provider="codex"] .window-last-week')
    return section?.querySelector('.history-summary')?.textContent &&
      !section.querySelector('.history-chart')
  }`)
  setPreferences(chartPrefs)
  lastWeekItem().click()
  await probeWhen(`p => !document.querySelector('.window-last-week') && document.querySelector('[data-provider="codex"] .bar-expected')`)
  chartMenu('余额趋势图')[3].click()
  await probeWhen(`p => !document.querySelector('[data-kind="balance"]') && document.querySelector('[data-kind="rate"]')`)
  chartMenu('消耗速率图')[3].click()
  await probeWhen(`p => !document.querySelector('.history-chart')`)
  assert.deepEqual(menu().items.slice(1, 12).map(item => item.type === 'separator' ? '|' : item.label), [
    '立即刷新', '刷新间隔', '|', '显示供应商', 'Codex', '额外供应商', '|', '外观和显示', '余额趋势图', '消耗速率图', '窗口'
  ], 'main menu order')
  const visibleCodex = () => menu().items.find(item => item.label === '显示供应商').submenu.items.find(item => item.label === 'OpenAI Codex')
  assert.equal(visibleCodex().checked, true)
  visibleCodex().click()
  assert.equal(preferences.visible.includes('codex'), false)
  assert.equal(visibleCodex().checked, false)
  assert.equal(normalizePreferences(preferences, extraIds()).visible.includes('codex'), false, 'hidden Codex preference survives reload')
  visibleCodex().click()
  assert.equal(visibleCodex().checked, true)
  const codexMenu = menu().items.find(item => item.label === 'Codex').submenu.items
  assert.deepEqual(codexMenu.map(item => item.label), ['显示', '按天显示', '显示上周用量'])
  assert.equal(codexMenu[1].checked, preferences.codexDaily)
  codexMenu[1].click()
  assert.equal(preferences.codexDaily, false)
  menu().items.find(item => item.label === 'Codex').submenu.items[1].click()
  assert.equal(preferences.codexDaily, true)
  const selectTheme = (index) => {
    const item = menu().items.find(({ label }) => label === '外观和显示').submenu.items.find(({ label }) => label === '主题').submenu.items[index]
    item.click()
  }
  selectTheme(1)
  await probeWhen('p => p.theme === "light"')
  const lightPalette = await win.webContents.executeJavaScript(`(() => {
    const card = getComputedStyle(document.querySelector('.provider-card'))
    return [card.color, card.backgroundColor, getComputedStyle(document.body).backgroundColor]
  })()`)
  expect('light theme text', lightPalette[0], 'rgb(21, 29, 44)')
  expect('light theme card', lightPalette[1], 'rgba(249, 250, 252, 0.82)')
  expect('light theme window stays transparent', lightPalette[2], 'rgba(0, 0, 0, 0)')
  await captureSmokeOutput('light')
  const savedBounds = win.getBounds()
  win.setBounds({ ...savedBounds, height: 240 })
  const scrollGutters = await win.webContents.executeJavaScript(`new Promise(resolve => requestAnimationFrame(() => {
    const cards = document.querySelector('#cards')
    cards.scrollTop = cards.scrollHeight
    requestAnimationFrame(() => {
      const last = cards.lastElementChild.getBoundingClientRect()
      const box = cards.getBoundingClientRect()
      resolve({ scroll: cards.scrollTop, left: last.left - box.left, right: box.right - last.right, bottom: box.bottom - last.bottom })
    })
  }))`)
  assert.ok(scrollGutters.scroll > 0 && scrollGutters.left >= 10 && scrollGutters.right >= 10 && scrollGutters.bottom >= 14, 'scrolling retains room for card shadows')
  await captureSmokeOutput('light-scrolled')
  win.setBounds(savedBounds)
  const originalThemeSource = nativeTheme.themeSource
  nativeTheme.themeSource = 'light'
  selectTheme(2)
  await probeWhen('p => p.theme === "light"')
  assert.equal(preferences.theme, 'system')
  nativeTheme.themeSource = 'dark'
  await probeWhen('p => p.theme === "dark"')
  assert.equal(preferences.theme, 'system', 'system changes preserve the saved preference')
  nativeTheme.themeSource = originalThemeSource
  selectTheme(0)
  await probeWhen('p => p.theme === "dark"')
  expect('dom order', JSON.stringify(probe.dom.cardOrder), JSON.stringify(PROVIDER_IDS))
  expect('glm used', probe.glm.used, 47)
  expect('glm level', probe.glm.level, 'lite')
  expect('glm error', probe.glm.error, null)
  expect('mcp hidden by default', probe.dom.glmLines, 0)
  expect('codex used', probe.codex.used, 28)
  expect('codex weekly', probe.codex.weekly, null)
  expect('codex credits', probe.codex.credits, 2)
  const tooltipAndRefresh = await win.webContents.executeJavaScript(`(() => {
    const line = document.querySelector('.credit-line')
    const tooltip = document.querySelector('#tooltip')
    line.dispatchEvent(new PointerEvent('pointerover', { bubbles: true }))
    const shown = !tooltip.hidden && tooltip.textContent.includes('1 张')
    line.dispatchEvent(new PointerEvent('pointerout', { bubbles: true }))
    const creditLine = line.textContent
    // 两侧同为灰色；虚线下划线只加在「共 N 张可用」上。
    const [creditLeft, creditRight] = [...line.children].map((node) => getComputedStyle(node))
    const creditStyle = {
      sameColor: creditLeft.color === creditRight.color,
      left: creditLeft.textDecorationLine + '/' + creditLeft.textDecorationStyle,
      right: creditRight.textDecorationLine + '/' + creditRight.textDecorationStyle
    }
    const refresh = document.querySelector('#refresh')
    document.body.classList.add('locked')
    const visible = getComputedStyle(refresh).opacity === '1'
    document.body.classList.add('refreshing')
    const buttonAnimation = getComputedStyle(refresh).animationName
    const iconAnimation = getComputedStyle(refresh.querySelector('.refresh-icon')).animationName
    document.body.classList.remove('locked', 'refreshing')
    return { shown, creditLine, creditStyle, hidden: tooltip.hidden, visible, buttonAnimation, iconAnimation,
      reducedMotion: matchMedia('(prefers-reduced-motion: reduce)').matches,
      nativeTitles: document.querySelectorAll('[title]').length }
  })()`)
  expect('credit expiry hover', tooltipAndRefresh.shown, true)
  expect('credit tooltip hides', tooltipAndRefresh.hidden, true)
  expect('refresh visible while locked', tooltipAndRefresh.visible, true)
  expect('refresh button stays still', tooltipAndRefresh.buttonAnimation, 'none')
  expect('refresh icon animation', tooltipAndRefresh.iconAnimation, tooltipAndRefresh.reducedMotion ? 'none' : 'spin')
  expect('no native title tooltips', tooltipAndRefresh.nativeTitles, 0)
  expect('credit line summary', tooltipAndRefresh.creditLine, '下次重置 1 天后共 2 张可用')
  expect('credit sides share one grey', tooltipAndRefresh.creditStyle.sameColor, true)
  expect('credit left side has no underline', tooltipAndRefresh.creditStyle.left, 'none/solid')
  expect('credit right side is dotted', tooltipAndRefresh.creditStyle.right, 'underline/dotted')
  // Codex 按天显示：周窗口切成 7 块并标日期；本周期内到期的重置券在条上留标记。
  const codexBar = () =>
    win.webContents.executeJavaScript(`(() => {
      const window = document.querySelector('[data-provider="codex"] .window')
      const bar = getComputedStyle(window.querySelector('.bar'))
      return {
        daily: window.classList.contains('window-daily'),
        mask: bar.maskImage || bar.webkitMaskImage,
        days: [...window.querySelectorAll('.bar-day')].map((node) => node.textContent),
        todayLabel: window.querySelector('.bar-day.is-today')?.textContent || '',
        seps: [...window.querySelectorAll('.bar-sep')].map((node) => node.style.left),
        resets: [...window.querySelectorAll('.bar-reset')].map((node) => node.style.left),
      }
    })()`)
  const weeklyResetAt = base + 3 * day
  const expectedDays = QuotaFormat.daySegments(weeklyResetAt, 7 * day).map((segment) => segment.label)
  const plain = await codexBar()
  expect('daily on by default', plain.daily, true)
  expect(
    'default day labels follow calendar',
    JSON.stringify(plain.days),
    JSON.stringify(expectedDays)
  )
  expect('in-period reset marker', plain.resets.length, 1)
  const markerPercent = Number(plain.resets[0].replace('%', ''))
  if (!(markerPercent > 70 && markerPercent < 75))
    failures.push(`reset marker position: ${plain.resets[0]}`)
  setPreferences({ codexDaily: false })
  expect('daily preference saved', (await probeWhen('p => p.codexDaily === false')).codexDaily, false)
  const merged = await codexBar()
  expect('daily class removed', merged.daily, false)
  expect('day labels removed', merged.days.length, 0)
  if (merged.mask !== 'none') failures.push(`day mask still present: ${merged.mask}`)
  setPreferences({ codexDaily: true })
  expect('daily preference restored', (await probeWhen('p => p.codexDaily === true')).codexDaily, true)
  const split = await codexBar()
  expect('weekly window split by day', split.daily, true)
  expect(
    'day labels follow calendar',
    JSON.stringify(split.days),
    JSON.stringify(expectedDays)
  )
  expect('boundary ticks between days', split.seps.length, expectedDays.length - 1)
  const sepPercents = split.seps.map((value) => Number(value.replace('%', '')))
  if (sepPercents.some((percent) => !(percent > 0 && percent < 100)))
    failures.push(`boundary tick out of range: ${split.seps.join(', ')}`)
  expect('today highlighted once', split.todayLabel, QuotaFormat.formatMonthDay(Date.now()))
  await captureSmokeOutput('daily')
  const clickLock = () => win.webContents.executeJavaScript('document.querySelector("#lock").click()')
  const lockView = () => win.webContents.executeJavaScript(`(() => {
    const button = document.querySelector('#lock')
    return {
      visible: getComputedStyle(button).visibility === 'visible' && Number(getComputedStyle(button).opacity) === 1,
      pressed: button.getAttribute('aria-pressed'),
      openIcon: getComputedStyle(button.querySelector('.lock-open')).display !== 'none',
      hint: button.dataset.tooltip
    }
  })()`)
  await clickLock()
  await probeWhen('p => p.locked === true')
  const lockedView = await lockView()
  expect('lock button stays visible', lockedView.visible, true)
  expect('lock button pressed', lockedView.pressed, 'true')
  expect('locked icon closes', lockedView.openIcon, false)
  expect('lock button offers to unlock', lockedView.hint, '解锁位置和大小')
  await clickLock()
  await probeWhen('p => p.locked === false')
  const unlockedView = await lockView()
  expect('unlock clears pressed state', unlockedView.pressed, 'false')
  expect('unlocked icon opens', unlockedView.openIcon, true)
  expect('codex plan', probe.codex.planType, 'prolite')
  expect('codex error', probe.codex.error, null)
  // 默认只显示当日一档，周/月隐藏。
  expect('total windows', probe.dom.windowCount, 2)
  // 时间进度预估层：GLM 5h（数据点 1h 剩余 → 80%）、Codex 每周（5400s 剩余 → >99%）。
  expect('ghost bar count', probe.dom.ghostBars, 2)
  const ghostWidths = probe.dom.ghostWidths.map((value) => Math.round(Number(value.replace('%', ''))))
  if (ghostWidths.length === 2) {
    if (ghostWidths[0] < 75 || ghostWidths[0] > 85)
      failures.push(`glm ghost width expected ~80%, got ${ghostWidths[0]}%`)
  } else failures.push(`expected 2 ghost widths, got ${JSON.stringify(ghostWidths)}`)
  // 开启 MCP 余额显示。
  setPreferences({ showMcp: true })
  const mcpProbe = await probeWhen('p => p.showMcp === true && p.dom.glmLines === 1')
  expect('mcp shown', mcpProbe.dom.glmLines, 1)
  // 卡片不透明度：切换档位后 CSS 变量跟随变化。
  setPreferences({ cardOpacity: 'solid' })
  const solidProbe = await probeWhen('p => p.cardOpacity === "solid"')
  const solidAlpha = await win.webContents.executeJavaScript(
    `getComputedStyle(document.querySelector('.provider-card')).backgroundColor`
  )
  if (!/rgba?\(17, ?18, ?21, ?1\)|rgba?\(17, ?18, ?21\)/.test(String(solidAlpha)))
    failures.push(`solid card background: ${solidAlpha}`)
  setPreferences({ cardOpacity: 'light' })
  await probeWhen('p => p.cardOpacity === "light"')
  const lightAlpha = await win.webContents.executeJavaScript(
    `getComputedStyle(document.querySelector('.provider-card')).backgroundColor`
  )
  const lightMatch = String(lightAlpha).match(/rgba?\(17, ?18, ?21, ?([\d.]+)\)/)
  if (!lightMatch || Math.abs(Number(lightMatch[1]) - 0.6) > 0.02)
    failures.push(`light card background: ${lightAlpha}`)
  setPreferences({ cardOpacity: 'medium' })
  await probeWhen('p => p.cardOpacity === "medium"')
  setPreferences({ visible: ['glm'] })
  await probeWhen('p => p.dom.cardOrder.join() === "glm"')
  setPreferences({ visible: [] })
  expect('empty visible rejected', preferences.visible.length, 1)
  setPreferences({ visible: PROVIDER_IDS })
  await probeWhen('p => p.dom.cardOrder.length === 2')
  // 折叠 GLM 卡片。
  setPreferences({ collapsed: { glm: true } })
  const collapsedProbe = await probeWhen('p => p.collapsed.glm === true && p.dom.glmCollapsed === true')
  expect('glm collapsed', collapsedProbe.dom.glmCollapsed, true)
  // 调整卡片顺序。
  setPreferences({ order: ['codex', 'glm'] })
  const wantedOrder = JSON.stringify(['codex', 'glm'])
  const wantedLiteral = JSON.stringify(wantedOrder)
  const orderedProbe = await probeWhen(
    `p => JSON.stringify(p.order) === ${wantedLiteral} && JSON.stringify(p.dom.cardOrder) === ${wantedLiteral}`
  )
  expect('reordered dom', JSON.stringify(orderedProbe.dom.cardOrder), wantedOrder)
  setPreferences({ collapsed: { glm: false } })
  await probeWhen('p => p.collapsed.glm === false && p.dom.glmCollapsed === false')
  // 回归：局部偏好更新（折叠/展开）不得重置已保存的卡片顺序。
  expect(
    'order survives partial update',
    JSON.stringify(orderedProbe.order),
    JSON.stringify(['codex', 'glm'])
  )
  expect('countdown text', QuotaFormat.formatCountdown(3725000), '1小时02分')
  await captureSmokeOutput()
  // 失败路径：全部失败时保留旧数据并标注错误。
  const failingContext = {
    ...stubContext,
    glmRequest: async () => { throw new Error('网络请求失败') },
    fetch: async () => {
      throw new Error('fetch failed')
    }
  }
  const before = await fs.readFile(historyFile, 'utf8')
  await refreshWithGlm(stubContext)
  const after = await fs.readFile(historyFile, 'utf8')
  assert.ok(after.startsWith(before), 'refresh appends to existing history')
  const added = after.slice(before.length).trim().split('\n').map((line) => JSON.parse(line))
  assert.deepEqual(added.map((record) => record.provider).sort(), process.platform === 'linux' ? ['glm'] : [...PROVIDER_IDS].sort())
  for (const record of added) {
    const provider = providers[record.provider]
    assert.equal(record.timestampMs, provider.dataAt)
    assert.ok(Number.isSafeInteger(record.timestampMs))
    assert.deepEqual(record.data, provider.data)
  }
  await refreshWithGlm(failingContext)
  assert.equal(await fs.readFile(historyFile, 'utf8'), after, 'stale values do not create history')
  const staleProbe = await probeWhen(
    'p => p.glm.error !== null && p.codex.error !== null'
  )
  expect('stale glm used', staleProbe.glm.used, 47)
  expect('stale glm error', staleProbe.glm.error, '网络请求失败')
  expect('stale codex used', staleProbe.codex.used, 28)
  await runDragSmoke()
  queueLayoutSave()
  await saving
  assert.equal(storageError, false, 'layout can be saved in the user data directory')
  const saved = JSON.parse(await fs.readFile(layoutFile, 'utf8'))
  assert.deepEqual(saved.preferences, preferences)
  // 同工作区切换成员即使网络失败也不能沿用旧快照。
  const scopeA = activeHistoryScope
  if (process.platform === 'linux') {
    assert.equal(scopeA, null)
    assert.equal(historyScopeError, true)
  } else {
    assert.ok(scopeA, 'synthetic account history is scoped')
    const legacyRecord = { provider: 'codex', timestampMs: Date.now(), sampleIntervalMs: 300000,
      historyScope: scopeA.slice(3), data: chartData }
    await fs.appendFile(historyFile, JSON.stringify(legacyRecord) + '\n')
  }
  fixtureMember = 'fictional-member-b'
  await refreshWithGlm(failingContext)
  assert.equal(providers.codex.data, null)
  assert.equal(samples.length, 0)
  if (process.platform !== 'linux') assert.notEqual(activeHistoryScope, scopeA)
  const scopeB = activeHistoryScope
  codexSample.rate_limit.primary_window.used_percent = 81
  await refreshWithGlm(stubContext)
  assert.equal(activeHistoryScope, scopeB)
  assert.deepEqual(samples.map(sample => sample.x), [19])
  codexSample.rate_limit.primary_window.used_percent = 28
  fixtureMember = 'fictional-member-a'
  await refreshWithGlm(failingContext)
  assert.equal(activeHistoryScope, scopeA)
  if (process.platform === 'linux') assert.equal(samples.length, 0)
  else assert.ok(samples.length >= 2, 'switching back restores only the matching history')
  const sameMemberCount = samples.length
  fixtureRevision++
  await refreshWithGlm(failingContext)
  assert.equal(activeHistoryScope, scopeA, 'token rotation preserves member history')
  assert.equal(samples.length, sameMemberCount, 'workspace-only legacy scope remains isolated')
  setPreferences({ rateChart: 'low', predictRate: true })
  const visibleState = JSON.stringify(state())
  assert.equal(visibleState.includes(fixtureAccount), false)
  assert.equal(visibleState.includes(fixtureMember), false)
  assert.equal(visibleState.includes(fixtureAccessToken), false)
  assert.equal(visibleState.includes(fixtureIdToken()), false)
  if (scopeA) assert.equal(visibleState.includes(scopeA), false)
  const historyText = await fs.readFile(historyFile, 'utf8')
  assert.equal(historyText.includes('fictional-shared-workspace'), false)
  assert.equal(historyText.includes('fictional-member-'), false)
  assert.equal(historyText.includes(fixtureAccessToken), false)
  assert.equal(historyText.includes(fixtureIdToken()), false)
  // 官方工作区切换保留旧 ID token，并用新 access token 声明当前工作区和同一成员。
  const switchedAccount = 'fictional-other-workspace'
  const switchedAccessToken = 'header.' + Buffer.from(JSON.stringify({
    'https://api.openai.com/auth': {
      chatgpt_account_id: switchedAccount, chatgpt_user_id: fixtureMember, user_id: 'fictional-auth-user'
    }
  })).toString('base64url') + '.signature'
  const switchedContext = {
    ...stubContext,
    readFile: async file => path.basename(file) === 'auth.json'
      ? JSON.stringify({ tokens: {
        id_token: fixtureIdToken(), access_token: switchedAccessToken, account_id: switchedAccount
      } })
      : stubContext.readFile(file)
  }
  const failingSwitchedContext = { ...switchedContext, fetch: failingContext.fetch }
  await refreshWithGlm(switchedContext)
  assert.equal(historyIdentityError, false)
  assert.equal(activeCodexAccount, JSON.stringify([switchedAccount, fixtureMember]))
  if (process.platform !== 'linux') assert.notEqual(activeHistoryScope, scopeA)
  assert.deepEqual(samples.map(sample => sample.x), [72], 'new workspace starts with its own sample')
  await refreshWithGlm(failingSwitchedContext)
  assert.equal(providers.codex.data.windows[0].usedPercent, 28, 'same switched workspace retains stale snapshot')
  assert.equal(samples.length, 1)
  await refreshWithGlm(failingContext)
  assert.equal(activeHistoryScope, scopeA)
  assert.equal(providers.codex.data, null, 'other workspace snapshot is not reused')
  if (process.platform === 'linux') assert.equal(samples.length, 0)
  else assert.ok(samples.length >= 2, 'original workspace history is restored')
  await refreshWithGlm(failingSwitchedContext)
  assert.equal(providers.codex.data, null, 'original workspace snapshot is not reused')
  if (process.platform === 'linux') assert.equal(samples.length, 0)
  else assert.deepEqual(samples.map(sample => sample.x), [72], 'switched workspace history is restored')
  fixtureMember = null
  const beforeMissingIdentity = await fs.readFile(historyFile, 'utf8')
  await refreshWithGlm(stubContext)
  assert.equal(historyIdentityError, true)
  assert.equal(activeHistoryScope, null)
  assert.equal(samples.length, 0, 'unknown identity cannot retain history')
  assert.equal(providers.codex.data.windows[0].usedPercent, 28, 'fresh quota remains available')
  const identityRecords = (await fs.readFile(historyFile, 'utf8'))
    .slice(beforeMissingIdentity.length).trim().split('\n').map(line => JSON.parse(line))
  assert.deepEqual(identityRecords.map(record => record.provider), ['glm'])
  await refreshWithGlm(failingContext)
  assert.equal(providers.codex.data, null, 'unknown identity cannot reuse a stale snapshot')
  const originalScope = historyScopeStore.forAccount
  historyScopeStore.forAccount = async () => { throw new Error('synthetic encryption failure') }
  fixtureMember = 'fictional-member-c'
  const beforeUnavailable = await fs.readFile(historyFile, 'utf8')
  await refreshWithGlm(stubContext)
  assert.equal(historyScopeError, true)
  assert.ok(samples.length, 'samples remain available in memory')
  const unavailableRecords = (await fs.readFile(historyFile, 'utf8'))
    .slice(beforeUnavailable.length).trim().split('\n').map(line => JSON.parse(line))
  assert.deepEqual(unavailableRecords.map(record => record.provider), ['glm'])
  historyScopeStore.forAccount = originalScope
  await refreshWithGlm(stubContext)
  if (process.platform === 'linux') {
    assert.equal(historyScopeError, true)
    assert.equal(activeHistoryScope, null)
  } else {
    assert.equal(historyScopeError, false)
    assert.ok(activeHistoryScope, 'history storage can recover on a later refresh')
  }
  const missingAuth = { ...failingContext, readFile: async () => { throw new Error('missing') } }
  await refreshWithGlm(missingAuth)
  assert.equal(activeCodexAccount, null)
  assert.equal(samples.length, 0)
  assert.equal(providers.codex.data, null)
  const extraFixture = {
    id: 'fixture', name: '虚构来源', website: 'https://example.com/ui/credits',
    auth: { env: 'FIXTURE_KEY', header: 'Authorization' }, request: { url: 'https://example.com/usage' },
    slots: [
      { id: 'primary', label: '当日', used: { path: ['day'], unit: 'percent' } },
      { id: 'weekly', label: '每周', used: { path: ['week'], unit: 'percent' } }
    ]
  }
  extraProviders = [validateConfig(extraFixture)]
  await fs.writeFile(extraConfigFile, JSON.stringify(extraProviders))
  preferences = normalizePreferences(preferences, extraIds())
  preferences = applyPreferencesPatch(preferences, { visible: [...PROVIDER_IDS, ...extraIds()] }, extraIds())
  if (process.platform !== 'linux') {
    // Real encrypted storage, synthetic credentials and transports; never use a real provider.
    persistentApprovals = true
    process.env.FIXTURE_KEY = fixtureKey
    const allowSynthetic = { resolve4: async () => ['8.8.8.8'], messageBox: async () => ({ response: 1 }), transport: async () => ({ day: 14, week: 22 }) }
    await confirmExtraProvider(extraFixture, allowSynthetic)
    assert.ok(approvedExtras.has('fixture'), 'synthetic consent is granted')
    const encryptedApproval = await fs.readFile(path.join(app.getPath('userData'), 'extra-approval-fixture.enc'))
    assert.equal(encryptedApproval.includes(fixtureKey), false, 'persistent consent does not contain a plaintext key')
    approvedExtras.clear()
    await restoreExtraApproval(extraFixture)
    assert.ok(approvedExtras.has('fixture'), 'saved consent restores after a simulated restart')
    await refreshExtra(extraFixture, async () => ({ day: 15, week: 23 }))
    assert.equal(providers.fixture.data.windows[0].usedPercent, 15)
    await refreshExtra(extraFixture, async () => { throw new Error('synthetic transient failure') })
    approvedExtras.clear()
    await restoreExtraApproval(extraFixture)
    assert.ok(approvedExtras.has('fixture'), 'transient request failure does not discard consent')
    const presentation = { ...extraFixture, name: '另一显示名称', website: 'https://example.com/new/path', slots: [{ ...extraFixture.slots[0], label: '新标签' }, extraFixture.slots[1]] }
    await fs.writeFile(extraConfigFile, JSON.stringify([presentation]))
    await reloadExtraProviders()
    assert.ok(approvedExtras.has('fixture'), 'presentation edits retain consent')
    approvedExtras.clear()
    await restoreExtraApproval(extraProviders[0])
    assert.ok(approvedExtras.has('fixture'), 'presentation edits retain consent across restart')
    const hidden = { ...presentation, visible: false }
    await fs.writeFile(extraConfigFile, JSON.stringify([hidden]))
    await reloadExtraProviders()
    assert.equal(approvedExtras.has('fixture'), false, 'hidden source makes no requests')
    await fs.writeFile(extraConfigFile, JSON.stringify([presentation]))
    await reloadExtraProviders()
    assert.ok(approvedExtras.has('fixture'), 'showing the same source restores consent')
    let attemptedNetwork = 0
    await refreshExtra(extraProviders[0], (config, credential, options) => requestJson(config, credential, { ...options, resolve4: async () => ['127.0.0.1'], request: () => { attemptedNetwork++; throw new Error('unexpected network') } }))
    assert.equal(attemptedNetwork, 0)
    assert.equal(approvedExtras.has('fixture'), false, 'changed DNS revokes restored consent before any request')
    await waitForRevocation('fixture')
    await restoreExtraApproval(extraProviders[0])
    assert.equal(approvedExtras.has('fixture'), false, 'DNS revocation survives restart')
    // Quit must wait for a pending durable revocation, including a delayed failure.
    const delayedRecord = { version: 1, ...approvalIdentity(extraProviders[0], `环境变量 FIXTURE_KEY\0${fixtureKey}`), addresses: ['8.8.8.8'] }
    await approvalStore.save('fixture', delayedRecord)
    const originalClear = approvalStore.clear
    const originalDialog = dialog.showMessageBox
    const originalQuit = app.quit
    const originalExit = app.exit
    const originalShowInactive = win.showInactive
    let rejectClear, exitAttempts = 0, quitErrors = 0
    try {
      approvalStore.clear = () => new Promise((_, reject) => { rejectClear = reject })
      dialog.showMessageBox = async () => { quitErrors++; return { response: 0 } }
      app.quit = () => { exitAttempts++ }
      win.showInactive = () => {}
      revokeExtra('fixture')
      app.emit('before-quit', { preventDefault() {} })
      await new Promise(resolve => setImmediate(resolve))
      assert.equal(typeof rejectClear, 'function')
      rejectClear(new Error('synthetic delayed revocation failure'))
      const waitEnd = Date.now() + 5000
      while (shutdownStarted && Date.now() < waitEnd) await new Promise(resolve => setTimeout(resolve, 10))
      assert.equal(shutdownStarted, false, 'failed durable revocation blocks quit')
      assert.equal(exitAttempts, 0, 'failure must not call app.quit')
      assert.equal(quitErrors, 1, 'failed revocation is reported on quit')
      assert.equal(win.isDestroyed(), false)
    } finally {
      approvalStore.clear = originalClear
      dialog.showMessageBox = originalDialog
      app.quit = originalQuit
      win.showInactive = originalShowInactive
    }
    revokeExtra('fixture')
    await waitForRevocation('fixture')
    assert.equal(await approvalStore.consume('fixture'), null, 'retry after failure persists revocation')
    // A revoke can arrive after approval saving has finished while layout is
    // still being written. The final exit gate must inspect that late job too.
    await approvalStore.save('fixture', delayedRecord)
    approvedExtras.set('fixture', { config: extraProviders[0], credential: fixtureKey, identity: { config: delayedRecord.config, credential: delayedRecord.credential }, addresses: delayedRecord.addresses, controller: new AbortController() })
    const priorSaving = saving
    let releaseLayout, approvalsSettled, lateQuitErrors = 0, lateExits = 0
    const approvalsReady = new Promise(resolve => { approvalsSettled = resolve })
    saving = new Promise(resolve => { releaseLayout = resolve })
    try {
      smokeQuitApprovalsHook = approvalsSettled
      dialog.showMessageBox = async () => { lateQuitErrors++; return { response: 0 } }
      app.quit = () => { lateExits++ }
      app.exit = () => { lateExits++ }
      win.showInactive = () => {}
      app.emit('before-quit', { preventDefault() {} })
      await approvalsReady
      approvalStore.clear = async () => { throw new Error('synthetic late revocation failure') }
      revokeExtra('fixture')
      await new Promise(resolve => setImmediate(resolve))
      releaseLayout()
      const deadline = Date.now() + 5000
      while (shutdownStarted && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 10))
      assert.equal(shutdownStarted, false, 'late failed revoke blocks quit')
      assert.equal(lateExits, 0)
      assert.equal(lateQuitErrors, 1)
    } finally {
      releaseLayout()
      saving = priorSaving
      smokeQuitApprovalsHook = null
      approvalStore.clear = originalClear
      dialog.showMessageBox = originalDialog
      app.quit = originalQuit
      app.exit = originalExit
      win.showInactive = originalShowInactive
    }
    revokeExtra('fixture')
    await waitForRevocation('fixture')
    assert.equal(await approvalStore.consume('fixture'), null, 'late failed revoke can be retried safely')
    const simulateQuitWithReload = async (duringQuit, reload = false) => {
      const previousTail = extraReloadTail
      const originalTrayDestroy = tray?.destroy
      let release, exits = 0
      const gate = new Promise(resolve => { release = resolve })
      extraReloadTail = gate.then(async () => { if (reload) await loadExtraProviders() })
      try {
        app.quit = () => { exits++ }
        app.exit = () => { exits++ }
        dialog.showMessageBox = async () => ({ response: 0 })
        win.showInactive = () => {}
        if (tray) tray.destroy = () => {}
        app.emit('before-quit', { preventDefault() {} })
        assert.equal(shutdownStarted, true)
        await duringQuit()
        release()
        const deadline = Date.now() + 5000
        while (!quitting && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 10))
        assert.equal(quitting, true, 'synthetic normal exit finishes')
        assert.equal(exits, 1)
      } finally {
        release()
        shutdownStarted = false
        quitting = false
        extraReloadTail = previousTail
        app.quit = originalQuit
        app.exit = originalExit
        dialog.showMessageBox = originalDialog
        win.showInactive = originalShowInactive
        if (tray) tray.destroy = originalTrayDestroy
      }
    }
    const grantForQuit = () => ({ config: extraProviders[0], credential: fixtureKey, identity: { config: delayedRecord.config, credential: delayedRecord.credential }, addresses: delayedRecord.addresses, controller: new AbortController() })
    await approvalStore.save('fixture', delayedRecord)
    approvedExtras.set('fixture', grantForQuit())
    await simulateQuitWithReload(async () => { revokeExtra('fixture') })
    assert.equal(await approvalStore.consume('fixture'), null, 'revocation initiated during quit is persisted')

    await approvalStore.save('fixture', delayedRecord)
    approvedExtras.set('fixture', grantForQuit())
    await fs.writeFile(extraConfigFile, JSON.stringify([{ ...presentation, request: { ...presentation.request, url: 'https://other.example/usage' } }]))
    await simulateQuitWithReload(async () => {}, true)
    assert.equal(await approvalStore.consume('fixture'), null, 'sensitive reload during quit persists revocation')

    extraProviders = [presentation]
    await fs.writeFile(extraConfigFile, JSON.stringify([{ ...presentation, name: '修改后的显示名称' }]))
    approvedExtras.set('fixture', grantForQuit())
    await approvalStore.clear('fixture') // The in-flight refresh consumed the record.
    await simulateQuitWithReload(async () => {}, true)
    assert.deepEqual(await approvalStore.consume('fixture'), delayedRecord, 'presentation reload during quit retains authorization')
    extraProviders = [presentation]
    await fs.writeFile(extraConfigFile, JSON.stringify([presentation]))
    persistentApprovals = false
    verifyCredentials = true
    await confirmExtraProvider(extraProviders[0], allowSynthetic)
    await fs.writeFile(extraConfigFile, JSON.stringify([{ ...presentation, visible: false }]))
    await reloadExtraProviders()
    assert.equal(approvedExtras.has('fixture'), false, 'session-only hidden source is paused')
    await fs.writeFile(extraConfigFile, JSON.stringify([presentation]))
    await reloadExtraProviders()
    assert.ok(approvedExtras.has('fixture'), 'session-only hidden source retains consent when shown')
    process.env.FIXTURE_KEY = 'different-synthetic-key'
    let staleCredentialRequests = 0
    await refreshExtra(extraProviders[0], async () => { staleCredentialRequests++; return { day: 1, week: 1 } })
    assert.equal(staleCredentialRequests, 0, 'session-only mode checks current credential before requesting')
    assert.equal(approvedExtras.has('fixture'), false)
    verifyCredentials = false
    delete process.env.FIXTURE_KEY
    extraProviders = [extraFixture]
    await fs.writeFile(extraConfigFile, JSON.stringify(extraProviders))
    delete process.env.FIXTURE_KEY
    let autoRequests = 0
    let autoPrompt
    let autoPrompted = new Promise(resolve => { autoPrompt = resolve })
    smokeAutoConnectHooks = {
      messageBox: async options => { if (options.type === 'warning') { assert.match(options.detail, /8\.8\.8\.8/); autoPrompt(); return { response: 0 } } },
      transport: async () => { autoRequests++; return { day: 14, week: 22 } }
    }
    await openGlmKeyDialog(extraFixture)
    await submitAndClose(fixtureKey)
    await autoPrompted
    await new Promise(resolve => setImmediate(resolve))
    assert.equal(autoRequests, 0, 'denying automatic confirmation never sends credentials')
    let autoFinished
    const autoConnected = new Promise(resolve => { autoFinished = resolve })
    smokeAutoConnectHooks = {
      messageBox: async options => { if (options.type === 'info') autoFinished(); return { response: 1 } },
      transport: async () => { autoRequests++; return { day: 14, week: 22 } }
    }
    await openGlmKeyDialog(extraFixture)
    await submitAndClose(fixtureKey)
    await autoConnected
    assert.equal(autoRequests, 1, 'saving prompts and tests only after confirmation')
    smokeAutoConnectHooks = null
    const binding = JSON.parse(await fs.readFile(path.join(app.getPath('userData'), 'extra-key-binding-fixture.json'), 'utf8'))
    const encrypted = await fs.readFile(path.join(app.getPath('userData'), `extra-key-v2-fixture-${binding.token}.enc`))
    assert.equal(encrypted.includes(fixtureKey), false, 'extra credential is encrypted separately')
    let unexpectedRequests = 0
    let unexpectedConsent = 0
    const changedSource = { ...extraFixture, request: { ...extraFixture.request, url: 'https://other.example/usage' } }
    const originalProviders = extraProviders
    extraProviders = [changedSource]
    await confirmExtraProvider(changedSource, { messageBox: async options => { if (options.type === 'warning') unexpectedConsent++; return { response: 1 } }, transport: async () => { unexpectedRequests++; return {} } })
    assert.equal(unexpectedConsent, 0, 'changed endpoint cannot use the saved key')
    assert.equal(unexpectedRequests, 0)
    extraProviders = originalProviders
    await extraKeyStore.reconcile([])
    await confirmExtraProvider(extraFixture, { messageBox: async options => { if (options.type === 'warning') unexpectedConsent++; return { response: 1 } }, transport: async () => { unexpectedRequests++; return {} } })
    assert.equal(unexpectedConsent, 0, 'removed and reused ID cannot use the saved key')
    assert.equal(unexpectedRequests, 0)
    await extraKeyStore.write(extraFixture, fixtureKey)
    let requests = 0
    const transport = async (_config, credential) => {
      requests++
      assert.equal(credential, fixtureKey)
      return { day: 14, week: 22 }
    }
    await confirmExtraProvider(extraFixture, { messageBox: async () => ({ response: 0 }), transport })
    assert.equal(requests, 0, 'denied confirmation cannot start a request')
    await confirmExtraProvider(extraFixture, { messageBox: async options => {
      if (options.type === 'warning') {
        assert.match(options.detail, /example\.com/)
        assert.match(options.detail, /本机加密保存的 API Key/)
        assert.doesNotMatch(options.detail, /fictional-glm-key/)
      }
      return { response: 1 }
    }, transport })
    assert.equal(requests, 1)
    assert.equal(JSON.stringify(state()).includes(fixtureKey), false, 'credential is absent from renderer state')
    await confirmExtraProvider(extraFixture, { messageBox: async () => ({ response: 0 }), transport })
    assert.equal(approvedExtras.has('fixture'), false, 'cancelling confirmation revokes the previous approval')
    assert.equal(providers.fixture.data, null, 'cancelled confirmation clears the old snapshot')
    assert.equal(providers.fixture.needsAuthorization, true)
    await win.webContents.executeJavaScript(`new Promise((resolve, reject) => {
      const start = Date.now()
      const check = () => {
        const note = document.querySelector('[data-provider="fixture"] .note')
        if (note && note.textContent === '请先在右键-额外供应商中配置 API。') return resolve()
        if (Date.now() - start > 5000) return reject(new Error('revoked state not rendered'))
        setTimeout(check, 50)
      }
      check()
    })`)
    await confirmExtraProvider(extraFixture, { messageBox: async () => ({ response: 1 }), transport: async () => { throw new Error('模拟连接失败') } })
    assert.equal(providers.fixture.error, '模拟连接失败')
    await win.webContents.executeJavaScript(`new Promise((resolve, reject) => {
      const start = Date.now()
      const check = () => {
        const note = document.querySelector('[data-provider="fixture"] .note')
        if (note && note.textContent === '查询失败：模拟连接失败') return resolve()
        if (Date.now() - start > 5000) return reject(new Error('connection failure not rendered'))
        setTimeout(check, 50)
      }
      check()
    })`)
    await confirmExtraProvider(extraFixture, { messageBox: async () => ({ response: 1 }), transport })
    assert.equal(requests, 2, 'reauthorization restores a fresh snapshot')
  } else {
    providers.fixture = { data: mapResponse(extraFixture, { day: 14, week: 22 }), dataAt: Date.now(), error: null }
  }
  providers.fixture.data.planType = 'sample-plan'
  providers.fixture.data.details = [{ label: '虚构配额', current: 2, total: 10, remaining: 8 }]
  extraFixture.display = { daily: true, balance: true, rate: true }
  extraFixture.slots[1].period = { value: 7, unit: 'days' }
  const menuForFixture = () => menu().items.find(item => item.label === '额外供应商').submenu.items.find(item => item.label === '虚构来源').submenu
  const originalExtraFile = await fs.readFile(extraConfigFile, 'utf8')
  const approvalBeforeViewChange = approvedExtras.get('fixture')
  assert.equal(menuForFixture().items.find(item => item.label === '按天分隔').checked, true)
  menuForFixture().items.find(item => item.label === '按天分隔').click()
  await displayStore.pending()
  await new Promise(resolve => setImmediate(resolve))
  assert.equal(state().extraProviders.find(item => item.id === 'fixture').display.daily, false)
  assert.equal(approvedExtras.get('fixture'), approvalBeforeViewChange, 'view changes do not revoke authorization')
  assert.equal(await fs.readFile(extraConfigFile, 'utf8'), originalExtraFile, 'view changes never rewrite the main JSON')
  assert.equal((await createExtraDisplayStore(path.join(app.getPath('userData'), 'extra-provider-views.json')).load()).fixture.daily, false)
  menuForFixture().items.find(item => item.label === '恢复视图默认设置').click()
  await displayStore.pending()
  await new Promise(resolve => setImmediate(resolve))
  assert.equal(state().extraProviders.find(item => item.id === 'fixture').display.daily, true)
  delete extraFixture.slots[1].period
  const extraChartTime = Date.now()
  Object.assign(providers.fixture.data.windows[1], { periodMs: 7 * 86400000, resetAt: extraChartTime + 86400000 })
  extraHistory.add('fixture', providers.fixture.data.windows, extraChartTime, 300000)
  setPreferences({ balanceChart: 'low', rateChart: 'low' })
  publish()
  await win.webContents.executeJavaScript(`new Promise((resolve, reject) => {
    const start = Date.now()
    const check = () => {
      const card = document.querySelector('[data-provider="fixture"]')
      if (card && card.querySelector('.extra-action')) return resolve()
      if (Date.now() - start > 5000) return reject(new Error('extra card not rendered'))
      setTimeout(check, 50)
    }
    check()
  })`)
  assert.equal(await win.webContents.executeJavaScript(`document.querySelectorAll('[data-provider="fixture"] .window').length`), 1)
  assert.equal(await win.webContents.executeJavaScript(`document.querySelector('[data-provider="fixture"] .extra-action').textContent`), '展开额外用量')
  assert.equal(await win.webContents.executeJavaScript(`document.querySelector('[data-provider="fixture"] .extra-website').textContent`), '打开网站')
  const originalOpenExternal = shell.openExternal
  let openedWebsite
  try {
    shell.openExternal = async url => { openedWebsite = url }
    await win.webContents.executeJavaScript(`document.querySelector('[data-provider="fixture"] .extra-website').click()`)
    await new Promise(resolve => setImmediate(resolve))
    assert.equal(openedWebsite, 'https://example.com/ui/credits', 'website button passes the full validated path')
  } finally { shell.openExternal = originalOpenExternal }
  await win.webContents.executeJavaScript(`document.querySelector('[data-provider="fixture"] .extra-action').click()`)
  assert.equal(await win.webContents.executeJavaScript(`document.querySelectorAll('[data-provider="fixture"] .window').length`), 2)
  assert.equal(await win.webContents.executeJavaScript(`document.querySelector('[data-provider="fixture"] .plan-chip').textContent`), 'sample-plan')
  assert.equal(await win.webContents.executeJavaScript(`document.querySelector('[data-provider="fixture"] .quota-line').textContent`), '虚构配额2/10（剩 8）')
  assert.equal(await win.webContents.executeJavaScript(`document.querySelectorAll('[data-provider="fixture"] .window-daily').length`), 1)
  assert.equal(await win.webContents.executeJavaScript(`document.querySelectorAll('[data-provider="fixture"] .history-chart').length`), 2)
  setPreferences({ balanceChart: 'off', rateChart: 'off' })
  delete extraFixture.display
  delete extraFixture.website
  publish()
  await win.webContents.executeJavaScript(`new Promise(resolve => setTimeout(resolve, 50))`)
  assert.equal(await win.webContents.executeJavaScript(`!!document.querySelector('[data-provider="fixture"] .extra-website')`), false)
  if (process.platform !== 'linux') {
    const deferred = []
    let extraCalls = 0
    const extraRequest = async () => {
      extraCalls++
      return await new Promise(resolve => deferred.push(resolve))
    }
    const before = (await fs.readFile(historyFile, 'utf8')).length
    const builtInRefresh = refresh({ ...stubContext, extraRequest })
    let deadline
    const completed = await Promise.race([
      builtInRefresh.then(() => true),
      new Promise(resolve => { deadline = setTimeout(() => resolve(false), 5000) })
    ])
    clearTimeout(deadline)
    assert.equal(completed, true, 'a stalled extra provider must not block built-in refresh')
    assert.equal(providers.glm.data.tokenWindow.usedPercent, 47)
    assert.equal(providers.codex.data.windows[0].usedPercent, 28)
    assert.ok((await fs.readFile(historyFile, 'utf8')).length > before, 'built-in history is written while the extra request is pending')
    assert.equal(extraCalls, 1)
    await refreshWithGlm({ ...stubContext, extraRequest })
    assert.equal(extraCalls, 1, 'do not overlap requests for the same approval')
    revokeExtra('fixture')
    approvedExtras.set('fixture', { config: extraFixture, credential: fixtureKey, controller: new AbortController() })
    await refreshWithGlm({ ...stubContext, extraRequest })
    assert.equal(extraCalls, 2, 'a new approval can start without waiting for the old request')
    deferred[1]({ day: 31, week: 22 })
    await new Promise(resolve => setImmediate(resolve))
    assert.equal(providers.fixture.data.windows[0].usedPercent, 31)
    deferred[0]({ day: 99, week: 22 })
    await new Promise(resolve => setImmediate(resolve))
    assert.equal(providers.fixture.data.windows[0].usedPercent, 31, 'stale approval cannot overwrite newer data')

    // A late DNS-change error from an old approval must not revoke a new one.
    let failOldRefresh
    const oldJob = refreshExtra(extraFixture, () => new Promise((_, reject) => { failOldRefresh = reject }))
    const confirmHooks = {
      resolve4: async () => ['8.8.8.8'],
      messageBox: async () => ({ response: 1 }),
      transport: async () => ({ day: 14, week: 22 })
    }
    await confirmExtraProvider(extraFixture, confirmHooks)
    const newApproval = approvedExtras.get('fixture')
    failOldRefresh(Object.assign(new Error('synthetic address change'), { code: 'EXTRA_DNS_CHANGED' }))
    await oldJob
    assert.equal(approvedExtras.get('fixture'), newApproval, 'stale failure cannot revoke a newer approval')

    const glmApprovalBeforeDnsChange = approvedExtras.get('glm')
    const glmDataBeforeDnsChange = providers.glm
    let dnsRequests = 0
    const changedDns = (config, credential, options) => requestJson(config, credential, {
      ...options, resolve4: async () => ['127.0.0.1'],
      request: () => { dnsRequests++; throw new Error('unexpected request') }
    })
    await refreshExtra(extraFixture, changedDns)
    assert.equal(dnsRequests, 0)
    assert.equal(newApproval.controller.signal.aborted, true)
    assert.equal(approvedExtras.has('fixture'), false, 'changed DNS revokes authorization')
    assert.equal(providers.fixture.data, null, 'changed DNS clears the stale snapshot')
    assert.equal(providers.fixture.needsAuthorization, true)
    assert.equal(approvedExtras.get('glm'), glmApprovalBeforeDnsChange, 'another provider keeps its authorization')
    assert.equal(providers.glm, glmDataBeforeDnsChange)
    await refreshExtra(extraFixture, () => { dnsRequests++; throw new Error('unexpected request') })
    assert.equal(dnsRequests, 0, 'restoring the old address does not restore authorization')
    let reconsents = 0
    await confirmExtraProvider(extraFixture, { ...confirmHooks, messageBox: async options => { if (options.type === 'warning') reconsents++; return { response: 1 } } })
    assert.equal(reconsents, 1)
    assert.ok(approvedExtras.has('fixture'), 'explicit confirmation grants a new approval')
    assert.equal(providers.fixture.data.windows[0].usedPercent, 14)

    // Exercise configuration reload and credential-save paths while DNS is stalled.
    let resolveDns
    let attemptedRequests = 0
    const waitingDns = (config, credential, options) => requestJson(config, credential, {
      ...options,
      resolve4: () => new Promise(resolve => { resolveDns = resolve }),
      request: () => { attemptedRequests++; throw new Error('unexpected request') }
    })
    refreshExtra(extraFixture, waitingDns)
    assert.equal(typeof resolveDns, 'function')
    const resolveOldDns = resolveDns
    const oldApproval = approvedExtras.get('fixture')
    await fs.writeFile(extraConfigFile, JSON.stringify([{ ...extraFixture, name: '更新后的虚构来源' }]))
    await reloadExtraProviders()
    assert.equal(oldApproval.controller.signal.aborted, true, 'editing revokes the in-flight request')
    resolveOldDns(['8.8.8.8'])
    await new Promise(resolve => setImmediate(resolve))
    assert.equal(attemptedRequests, 0, 'editing prevents an HTTPS request after DNS')

    let replacement = extraProviders.find(item => item.id === 'fixture')
    assert.notEqual(replacement, extraFixture)
    await extraKeyStore.write(replacement, fixtureKey)
    const originalRenameForInvalidation = fs.rename
    fs.rename = async (from, to) => {
      if (to === path.join(app.getPath('userData'), 'extra-key-binding-fixture.json')) throw new Error('synthetic marker failure')
      return originalRenameForInvalidation(from, to)
    }
    try {
      await fs.writeFile(extraConfigFile, JSON.stringify([{ ...replacement, request: { ...replacement.request, url: 'https://other.example/usage' } }]))
      await reloadExtraProviders()
      assert.match(extraConfigError, /身份变更.*未生效/)
      assert.equal(extraProviders[0], replacement, 'changed identity is not accepted when invalidation cannot be persisted')
      assert.equal(approvedExtras.has('fixture'), false)
      await fs.writeFile(extraConfigFile, JSON.stringify([replacement]))
      await reloadExtraProviders()
      assert.match(extraConfigError, /身份变更.*未生效/, 'switching back cannot bypass pending invalidation')
    } finally { fs.rename = originalRenameForInvalidation }
    await reloadExtraProviders()
    assert.equal(extraConfigError, null)
    assert.equal(await extraKeyStore.read(replacement), '')
    await extraKeyStore.write(replacement, fixtureKey)
    const openBeforeReadFailure = fs.open
    fs.open = async (file, ...args) => {
      if (file === path.join(app.getPath('userData'), 'extra-key-binding-fixture.json')) throw Object.assign(new Error('synthetic read denial'), { code: 'EACCES' })
      return openBeforeReadFailure(file, ...args)
    }
    try {
      const independent = { ...replacement, id: 'independent', name: '虚构独立来源' }
      await fs.writeFile(extraConfigFile, JSON.stringify([{ ...replacement, request: { ...replacement.request, url: 'https://other.example/usage' } }, independent]))
      await reloadExtraProviders()
      assert.equal(extraConfigError, null)
      assert.equal(blockedExtraIds.has('fixture'), true)
      assert.equal(extraProviders.find(item => item.id === 'fixture'), replacement, 'unreadable marker prevents accepting changed identity')
      assert.ok(extraProviders.some(item => item.id === 'independent'), 'other provider remains available')
      const fixtureMenu = menu().items.find(item => item.label === '额外供应商').submenu.items.find(item => item.label === replacement.name).submenu.items
      assert.equal(fixtureMenu.find(item => item.label === '测试连接').enabled, false)
      assert.ok(fixtureMenu.some(item => item.label.includes('密钥绑定无法读取')))
      await confirmExtraProvider(replacement, { messageBox: async () => { throw new Error('unverified identity cannot request consent') } })
    } finally { fs.open = openBeforeReadFailure }
    await fs.writeFile(extraConfigFile, JSON.stringify([replacement]))
    await reloadExtraProviders()
    assert.equal(blockedExtraIds.has('fixture'), false)
    assert.equal(await extraKeyStore.read(replacement), '', 'read recovery persists invalidation')
    await extraKeyStore.write(replacement, fixtureKey)
    let answerConsent, signalConsent, resumeReconcile, signalReconcile
    const consentShown = new Promise(resolve => { signalConsent = resolve })
    const reconcileStarted = new Promise(resolve => { signalReconcile = resolve })
    let lateRequests = 0
    const pendingConsent = confirmExtraProvider(replacement, {
      messageBox: async options => {
        if (options.type !== 'warning') return { response: 1 }
        signalConsent()
        return await new Promise(resolve => { answerConsent = resolve })
      },
      transport: async () => { lateRequests++; return { day: 14, week: 22 } }
    })
    await consentShown
    const originalReconcile = extraKeyStore.reconcile
    extraKeyStore.reconcile = async configs => {
      signalReconcile()
      await new Promise(resolve => { resumeReconcile = resolve })
      return originalReconcile(configs)
    }
    try {
      await fs.writeFile(extraConfigFile, JSON.stringify([{ ...replacement, request: { ...replacement.request, url: 'https://other.example/usage' } }]))
      const reloading = reloadExtraProviders()
      await reconcileStarted
      answerConsent({ response: 1 })
      await pendingConsent
      assert.equal(lateRequests, 0, 'configuration change revokes pending consent before binding reconciliation finishes')
      resumeReconcile()
      await reloading
    } finally { extraKeyStore.reconcile = originalReconcile }
    await fs.writeFile(extraConfigFile, JSON.stringify([replacement]))
    await reloadExtraProviders()
    replacement = extraProviders.find(item => item.id === 'fixture')
    assert.equal(await extraKeyStore.read(replacement), '', 'A to B to A does not restore the previous credential')
    await extraKeyStore.write(replacement, fixtureKey)
    resolveDns = null
    const connection = confirmExtraProvider(replacement, {
      messageBox: async () => ({ response: 1 }),
      transport: waitingDns
    })
    const waitStart = Date.now()
    while (!resolveDns && Date.now() - waitStart < 5000) await new Promise(resolve => setImmediate(resolve))
    assert.equal(typeof resolveDns, 'function', 'connection test starts its DNS lookup')
    const pendingApproval = pendingExtras.get('fixture')
    await openGlmKeyDialog(replacement)
    await submitAndClose('another-fictional-key')
    assert.equal(pendingApproval.controller.signal.aborted, true, 'saving a new credential revokes the pending test')
    resolveDns(['8.8.8.8'])
    await connection
    await new Promise(resolve => setImmediate(resolve))
    assert.equal(attemptedRequests, 0, 'credential change must prevent an HTTPS request after DNS')

    const successHooks = {
      messageBox: async () => ({ response: 1 }),
      transport: async () => ({ day: 14, week: 22 })
    }
    const assertUnauthorized = async () => {
      assert.equal(approvedExtras.has('fixture'), false)
      assert.equal(providers.fixture.data, null)
      assert.equal(providers.fixture.needsAuthorization, true)
      await win.webContents.executeJavaScript(`new Promise((resolve, reject) => {
        const start = Date.now()
        const check = () => {
          const note = document.querySelector('[data-provider="fixture"] .note')
          if (note && note.textContent === '请先在右键-额外供应商中配置 API。') return resolve()
          if (Date.now() - start > 5000) return reject(new Error('revoked state not rendered'))
          setTimeout(check, 50)
        }
        check()
      })`)
    }
    await confirmExtraProvider(replacement, successHooks)
    assert.equal(providers.fixture.data.windows[0].usedPercent, 14)
    const savedRename = fs.rename
    await openGlmKeyDialog(replacement)
    const savedUnlink = fs.unlink
    fs.rename = async () => { throw new Error('synthetic write failure') }
    fs.unlink = async () => {}
    let failedSave
    try {
      failedSave = await keyDialog.webContents.executeJavaScript('window.glmKeyDialog.save("fictional-failed-key")')
    } finally { fs.rename = savedRename; fs.unlink = savedUnlink }
    assert.equal(failedSave.ok, false)
    await assertUnauthorized()
    const dialogClosed = new Promise(resolve => keyDialog.once('closed', resolve))
    await keyDialog.webContents.executeJavaScript('window.glmKeyDialog.cancel()')
    await dialogClosed

    // A revoked or replaced credential read must not resurrect authorization.
    let finishOpen
    let consentPrompts = 0
    let requestsAfterRevoke = 0
    const savedOpen = fs.open
    fs.open = async (file, ...args) => {
      if (typeof file === 'string' && file.includes('extra-key-v2-fixture-'))
        await new Promise(resolve => { finishOpen = resolve })
      return await savedOpen(file, ...args)
    }
    try {
      const waitingCredential = confirmExtraProvider(replacement, {
        messageBox: async () => { consentPrompts++; return { response: 1 } },
        transport: async () => { requestsAfterRevoke++; return { day: 14, week: 22 } }
      })
      const started = Date.now()
      while (!finishOpen && Date.now() - started < 5000) await new Promise(resolve => setImmediate(resolve))
      assert.equal(typeof finishOpen, 'function')
      revokeExtra('fixture')
      finishOpen()
      await waitingCredential
    } finally { fs.open = savedOpen }
    assert.equal(consentPrompts, 0)
    assert.equal(requestsAfterRevoke, 0)
    await assertUnauthorized()

  }
  // Exercise edits to the actual configuration file without any network traffic.
  {
    const originalConfig = JSON.stringify([extraFixture])
    await fs.writeFile(extraConfigFile, originalConfig)
    await reloadExtraProviders()
    assert.equal(await fs.readFile(extraConfigFile, 'utf8'), originalConfig, 'legacy file is never rewritten')
    const loaded = extraProviders[0]
    const approval = { config: loaded, credential: fixtureKey, controller: new AbortController() }
    approvedExtras.set(loaded.id, approval)
    await reloadExtraProviders()
    assert.equal(approvedExtras.get(loaded.id), approval, 'unchanged file keeps authorization')
    await fs.writeFile(extraConfigFile, JSON.stringify({ providers: [{ ...extraFixture, name: '文件修改后的来源' }, { ...extraFixture, id: 'new-fixture', name: '新增来源' }], examples: {} }))
    await refreshWithGlm({ ...stubContext, reloadExtra: true, extraRequest: async () => { throw new Error('unexpected extra request') } })
    assert.equal(approval.controller.signal.aborted, true, 'editing revokes prior authorization')
    assert.equal(extraProviders.length, 2)
    assert.equal(extraProviders[0].name, '文件修改后的来源')
    setPreferences({ visible: ['fixture'] })
    await updateExtraDisplay('fixture', 'balance', true)
    const visibleApproval = { config: extraProviders[0], credential: fixtureKey, controller: new AbortController() }
    approvedExtras.set('fixture', visibleApproval)
    await fs.writeFile(extraConfigFile, JSON.stringify({ providers: [{ ...extraFixture, visible: false }] }))
    let hiddenRequests = 0
    await refreshWithGlm({ ...stubContext, reloadExtra: true, extraRequest: async () => { hiddenRequests++; return { day: 1, week: 2 } } })
    assert.equal(visibleApproval.controller.signal.aborted, true)
    assert.deepEqual(state().preferences.visible, ['glm'], 'a built-in card is temporarily visible')
    await probeWhen(`p => p.dom.cardOrder.length === 1 && p.dom.cardOrder[0] === 'glm'`)
    assert.deepEqual(preferences.visible, ['fixture'], 'the saved selection remains intact')
    const visibilityMenu = () => menu().items.find(item => item.label === '显示供应商').submenu.items
    assert.equal(visibilityMenu().find(item => item.label === 'GLM Coding Plan').checked, true)
    visibilityMenu().find(item => item.label === 'GLM Coding Plan').click()
    assert.deepEqual(preferences.visible, ['fixture'], 'fallback cannot be unchecked as the last visible card')
    assert.equal(state().extraProviders.some(item => item.id === 'fixture'), false)
    await confirmExtraProvider(extraProviders[0], { messageBox: async () => { throw new Error('hidden provider cannot request consent') } })
    refreshExtra(extraProviders[0], async () => { hiddenRequests++; return {} })
    assert.equal(hiddenRequests, 0)
    await fs.writeFile(extraConfigFile, JSON.stringify({ providers: [{ ...extraFixture, visible: true }] }))
    await refreshWithGlm({ ...stubContext, reloadExtra: true, extraRequest: async () => { hiddenRequests++; return { day: 1, week: 2 } } })
    await extraRefreshes.get('fixture')?.promise
    assert.deepEqual(state().preferences.visible, ['fixture'], 'unhide restores the saved choice')
    await probeWhen(`p => p.dom.cardOrder.length === 1 && p.dom.cardOrder[0] === 'fixture'`)
    assert.deepEqual(preferences.visible, ['fixture'])
    assert.equal(approvedExtras.has('fixture'), true, 'unhide retains the previous authorization')
    assert.equal(state().extraProviders.find(item => item.id === 'fixture').display.balance, true, 'view override survives hiding and revocation')
    assert.equal(hiddenRequests, 1, 'unhide resumes the previously authorized refresh')
    await fs.writeFile(extraConfigFile, JSON.stringify({ providers: [{ ...extraFixture, visible: false }] }))
    await reloadExtraProviders()
    visibilityMenu().find(item => item.label === 'OpenAI Codex').click()
    assert.deepEqual(state().preferences.visible, ['codex'])
    visibilityMenu().find(item => item.label === 'OpenAI Codex').click()
    assert.deepEqual(state().preferences.visible, ['codex'], 'hidden selections cannot satisfy the minimum')
    await fs.writeFile(extraConfigFile, JSON.stringify({ providers: [{ ...extraFixture, visible: true }] }))
    await reloadExtraProviders()
    assert.deepEqual(state().preferences.visible, ['codex', 'fixture'])
    const pending = { config: extraProviders[0], credential: fixtureKey, controller: new AbortController() }
    pendingExtras.set(extraProviders[0].id, pending)
    await fs.writeFile(extraConfigFile, '{ invalid')
    await refreshWithGlm({ ...stubContext, reloadExtra: true, extraRequest: async () => { throw new Error('unexpected extra request') } })
    assert.equal(pending.controller.signal.aborted, true, 'invalid file revokes pending authorization')
    assert.ok(extraConfigError)
    assert.equal(await fs.readFile(extraConfigFile, 'utf8'), '{ invalid', 'invalid edits are preserved')
    let confirmations = 0
    await confirmExtraProvider(extraProviders[0], { messageBox: async () => { confirmations++; return { response: 1 } } })
    assert.equal(confirmations, 0, 'invalid config cannot be authorized')
    await fs.writeFile(extraConfigFile, JSON.stringify({ providers: [] }))
    await reloadExtraProviders()
    assert.equal(extraConfigError, null)
    assert.deepEqual(extraProviders, [])
    if (process.platform !== 'linux') {
      const broken = { ...extraFixture, id: 'broken', name: '虚构损坏来源', auth: { ...extraFixture.auth, env: 'QUOTA_DECK_SMOKE_ONLY_KEY' } }
      const healthy = { ...extraFixture, id: 'healthy', name: '虚构正常来源' }
      const envOnly = { ...extraFixture, id: 'env-only', name: '虚构环境变量来源', auth: { ...extraFixture.auth, env: 'QUOTA_DECK_SMOKE_ONLY_KEY' } }
      await fs.writeFile(path.join(app.getPath('userData'), 'extra-key-binding-broken.json'), '{ invalid')
      await fs.writeFile(extraConfigFile, JSON.stringify({ providers: [broken, healthy, envOnly] }))
      await reloadExtraProviders()
      assert.equal(extraConfigError, null, 'one invalid binding does not invalidate the providers file')
      assert.equal(blockedExtraIds.has('broken'), true)
      assert.equal(extraProviders.some(item => item.id === 'broken'), false, 'unverified identity is not accepted')
      await extraKeyStore.write(extraProviders.find(item => item.id === 'healthy'), fixtureKey)
      await reloadExtraProviders()
      let requests = 0
      const previousEnv = process.env.QUOTA_DECK_SMOKE_ONLY_KEY
      process.env.QUOTA_DECK_SMOKE_ONLY_KEY = fixtureKey
      try {
        const hooks = { messageBox: async () => ({ response: 1 }), transport: async () => { requests++; return { day: 14, week: 22 } } }
        await confirmExtraProvider(extraProviders.find(item => item.id === 'env-only'), hooks)
        await confirmExtraProvider(extraProviders.find(item => item.id === 'healthy'), hooks)
        assert.equal(requests, 2, 'other environment and healthy stored credentials remain usable')
      } finally {
        if (previousEnv === undefined) delete process.env.QUOTA_DECK_SMOKE_ONLY_KEY
        else process.env.QUOTA_DECK_SMOKE_ONLY_KEY = previousEnv
      }
    }
  }
  {
    await fs.writeFile(extraConfigFile, JSON.stringify({ providers: [{ ...extraFixture, id: 'fixture-auto' }] }))
    await reloadExtraProviders()
    const config = extraProviders[0]
    const read = async () => ({ credential: 'synthetic-key', source: 'fixture' })
    const resolve = async () => ['8.8.8.8']
    let calls = 0
    const transport = async (_config, _key, options) => {
      calls++
    assert.ok(Array.isArray(options.approvedAddresses))
      return { day: 14, week: 22 }
    }
    await refreshExtraAutomatically(config, transport, read, resolve)
    assert.equal(calls, 1, 'configured provider refreshes without confirmation')
    assert.equal(providers['fixture-auto'].data.windows[0].usedPercent, 14)
    await refreshExtraAutomatically(config, async () => { throw new Error('synthetic failure') }, read, resolve)
    assert.equal(providers['fixture-auto'].error, 'synthetic failure', 'connection errors appear on the card')
    let release, started
    const entered = new Promise(resolve => { started = resolve })
    const pending = refreshExtraAutomatically(config, () => new Promise(resolve => { release = resolve; started() }), read, resolve)
    await entered
    revokeExtra('fixture-auto')
    release({ day: 99, week: 99 })
    await pending
    assert.equal(providers['fixture-auto'].data, null, 'a revoked request cannot publish stale data')
    await refreshExtraAutomatically(config, transport, async () => ({ credential: '', source: 'fixture' }), resolve)
    assert.match(providers['fixture-auto'].error, /配置 API Key/)
    await refreshExtraAutomatically(config, transport, read, resolve)
    assert.equal(calls, 2, 'refresh resumes after a credential is configured')
  }
  console.log('Quota Deck: layout and encrypted GLM key storage verified')
  if (failures.length) {
    console.error(`Quota Deck smoke failed:\n  ${failures.join('\n  ')}`)
    process.exitCode = 1
  } else console.log('Quota Deck smoke passed')
}

async function start() {
  let saved = null
  if (!demo || smoke) {
    try { displayOverrides = await displayStore.load(); displaySettingsReady = true } catch { displaySettingsError = true }
  }
  if (!demo) {
    await reloadExtraProviders()
    try {
      saved = JSON.parse(await fs.readFile(layoutFile, 'utf8'))
    } catch (error) {
      if (error.code !== 'ENOENT') storageError = true
    }
  }
  alwaysOnTop = saved?.alwaysOnTop !== false
  locked = saved?.locked === true
  preferences = normalizePreferences(duplicateGlmExample && saved?.preferences ? migrateGlmExamplePreferences(saved.preferences) : saved?.preferences, extraIds())
  intervalMinutes = INTERVAL_CHOICES.includes(saved?.intervalMinutes)
    ? saved.intervalMinutes
    : DEFAULT_INTERVAL
  const areas = [
    screen.getPrimaryDisplay(),
    ...screen.getAllDisplays().filter((display) => display.id !== screen.getPrimaryDisplay().id)
  ].map((display) => display.workArea)
  win = new BrowserWindow({
    icon: appIconPath,
    ...restoreBounds(saved?.bounds, areas),
    minWidth: MIN_WIDTH,
    minHeight: MIN_HEIGHT,
    frame: false,
    transparent: true,
    backgroundColor: '#00000000',
    // 透明窗口原生缩放在 Windows 上不可靠，改用自定义手柄 + setBounds。
    resizable: false,
    maximizable: false,
    fullscreenable: false,
    hasShadow: false,
    skipTaskbar: true,
    alwaysOnTop,
    show: false,
    webPreferences: {
      preload: path.join(__dirname, 'preload.cjs'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true
    }
  })
  win.setMenu(null)
  // skipTaskbar 只把任务栏按钮删除一次，不是窗口的持久属性。explorer 重启后，
  // 新任务栏会重新登记所有可见窗口（托盘图标由 Chromium 自行恢复），所以定期重申，
  // 让托盘始终是唯一入口。
  win.on('show', maintainWindowFlags)
  setInterval(maintainWindowFlags, TASKBAR_REASSERT_MS).unref()
  win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }))
  win.webContents.on('will-navigate', (event) => event.preventDefault())
  // 渲染进程的警告／错误与崩溃原因进主进程日志，便于真实模式排障。
  win.webContents.on('console-message', (event) => {
    const level = event?.level ?? event?.sender?.level
    const message = event?.message ?? event?.sender?.message
    // 0/1 是 info 与 warning，2/3 是 error 与 warning（旧签名）。
    if ((Number.isFinite(level) && level >= 2) || String(message).includes('Uncaught'))
      console.log(`[renderer] ${message}`)
  })
  win.webContents.on('render-process-gone', (_event, details) =>
    console.error(`renderer gone: ${details.reason}`)
  )
  win.webContents.on('did-fail-load', (_event, code, description, url, isMain) => {
    if (isMain) console.error(`load failed ${code} ${description} ${url}`)
  })
  win.webContents.session.setPermissionRequestHandler((_contents, _permission, callback) =>
    callback(false)
  )
  win.on('move', scheduleSave)
  win.on('resize', scheduleSave)
  win.on('blur', () => {
    stopGesture()
  })
  win.on('close', (event) => {
    if (!quitting) {
      event.preventDefault()
      stopGesture()
      win.hide()
    }
  })
  ipcMain.handle('quota:state', (event) => (fromWindow(event) ? state() : null))
  ipcMain.on('quota:menu', (event) => {
    if (fromWindow(event)) menu().popup({ window: win })
  })
  ipcMain.on('quota:lock', (event, enabled) => {
    if (fromWindow(event) && typeof enabled === 'boolean') setLocked(enabled)
  })
  ipcMain.on('quota:refresh', (event) => {
    if (fromWindow(event)) refreshNow()
  })
  ipcMain.on('quota:interval', (event, minutes) => {
    if (fromWindow(event) && Number.isFinite(minutes)) setIntervalMinutes(Number(minutes))
  })
  ipcMain.on('quota:preferences', (event, update) => {
    if (fromWindow(event)) setPreferences(update)
  })
  ipcMain.on('quota:glm-key', (event) => {
    if (fromWindow(event) && !demo) void openGlmKeyDialog(glmConfig)
  })
  ipcMain.on('quota:extra-website', (event, id) => {
    if (!fromWindow(event) || typeof id !== 'string') return
    const config = id === 'glm' ? glmConfig : extraProviders.find(item => item.id === id)
    if (config?.website) void shell.openExternal(config.website)
  })
  ipcMain.handle('glm-key:save', async (event, value) => {
    if (!fromKeyDialog(event) || keySaving || typeof value !== 'string' || value.length > 512)
      return { ok: false, error: '无法保存 GLM API Key' }
    const key = value.trim()
    if (key && !/^[\x21-\x7e]+$/.test(key))
      return { ok: false, error: 'Key 不能包含空格、换行或非 ASCII 字符' }
    keySaving = true
    try {
      const extraConfig = keyDialogProvider
      if (extraConfig && (!knownConfig(extraConfig) || (extraConfig !== glmConfig && (extraConfigTransition || extraConfigError || blockedExtraIds.has(extraConfig.id))))) throw new Error('供应商配置正在更新或已变更，请重新打开 API 配置窗口')
      if (extraConfig) revokeExtra(providerId(extraConfig))
      if (extraConfig) await waitForRevocation(providerId(extraConfig))
      if (extraConfig && extraConfig !== glmConfig) await extraKeyStore.write(extraConfig, key)
      else await glmKeyStore.write(key)
      if (extraConfig) {
        if (!knownConfig(extraConfig) || (extraConfig !== glmConfig && (extraConfigTransition || extraConfigError || blockedExtraIds.has(extraConfig.id)))) throw new Error('API Key 已保存，但配置已变化，请重新打开 API 配置窗口')
        revokeExtra(providerId(extraConfig))
        keyDialogAutoConnect = key ? extraConfig : null
        providers[providerId(extraConfig)] = { data: null, error: null, needsAuthorization: true }
        publish()
      }
      return { ok: true }
    } catch (error) {
      return { ok: false, error: error.message }
    } finally {
      keySaving = false
    }
  })
  ipcMain.on('glm-key:cancel', (event) => {
    if (fromKeyDialog(event)) keyDialog.close()
  })
  ipcMain.on('quota:move-start', (event) => {
    if (!fromWindow(event) || locked) return
    stopGesture()
    gesture = {
      edge: null,
      bounds: win.getBounds(),
      point: screen.getCursorScreenPoint(),
      areas: screen.getAllDisplays().map((display) => display.workArea)
    }
  })
  ipcMain.on('quota:resize-start', (event, edge) => {
    if (
      !fromWindow(event) ||
      locked ||
      !['n', 's', 'e', 'w', 'ne', 'nw', 'se', 'sw'].includes(edge)
    )
      return
    stopGesture()
    gesture = {
      edge,
      bounds: win.getBounds(),
      point: screen.getCursorScreenPoint(),
      areas: screen.getAllDisplays().map((display) => display.workArea)
    }
  })
  ipcMain.on('quota:gesture-step', (event) => {
    if (!fromWindow(event) || locked || !gesture) return
    // 原生 DIP 坐标换算，避免渲染进程 screenX 缩放差异。
    const point = screen.getCursorScreenPoint()
    const dx = point.x - gesture.point.x
    const dy = point.y - gesture.point.y
    const bounds = gesture.edge
      ? resizeBounds(
          gesture.bounds,
          gesture.edge,
          dx,
          dy,
          screen.getDisplayMatching(gesture.bounds).workArea
        )
      : moveBounds(gesture.bounds, dx, dy, gesture.areas)
    win.setBounds(bounds)
  })
  ipcMain.on('quota:gesture-end', (event) => {
    if (fromWindow(event)) stopGesture()
  })
  if (!smoke || app.isPackaged) {
    tray = new Tray(process.platform === 'win32'
      ? appIconPath
      : nativeImage.createFromPath(appIconPath).resize({ width: 22 }))
    tray.setToolTip(traySummary())
    tray.on('click', show)
    tray.on('right-click', () => menu().popup())
  }
  await win.loadFile(path.join(__dirname, 'index.html'))
  publish()
  if (!smoke) {
    if (!demo && persistentApprovals) for (const config of [glmConfig, ...extraProviders]) await restoreExtraApproval(config)
    if (shutdownStarted) return
    show()
    scheduleNextRefresh()
    void refresh()
  } else {
    try {
      await runSmoke()
    } catch (error) {
      console.error(error)
      process.exitCode = 1
    }
    if (!process.env.QUOTA_DECK_SMOKE_DIR)
      console.log(
        `Smoke data was kept in ${app.getPath('userData')}; run through scripts/start-desktop.mjs to remove it automatically.`
      )
    app.quit()
  }
}

if (!smoke && !app.requestSingleInstanceLock()) app.quit()
else {
  app.on('second-instance', () => {
    if (win) show()
  })
  app
    .whenReady()
    .then(start)
    .catch((error) => {
      console.error('Quota Deck failed to start. Check the Electron runtime.')
      if (smoke) console.error(error)
      process.exitCode = 1
      app.quit()
    })
}

nativeTheme.on('updated', () => { if (preferences.theme === 'system') publish() })

app.on('before-quit', (event) => {
  if (quitting) return
  event.preventDefault()
  if (shutdownStarted) return
  shutdownStarted = true
  const retainedApprovals = [...approvedExtras.entries()].map(([id, approval]) => ({ id, approval, securityRevision: extraSecurityRevisions.get(id) || 0 }))
  const refreshJobs = [...extraRefreshes.values()].map(job => job.promise)
  for (const id of new Set([...approvedExtras.keys(), ...pendingExtras.keys(), ...automaticExtraRefreshes.keys()])) revokeExtra(id, { persist: false })
  stopGesture()
  clearTimeout(saveTimer)
  clearTimeout(refreshTimer)
  saveLayout()
  const saveApprovals = persistentApprovals ? Promise.allSettled([...refreshJobs, extraReloadTail, ...approvalRestores]).then(async results => {
    if (results.some(result => result.status === 'rejected')) throw new Error('授权状态未能保存')
    await waitForAllApprovalRevocations()
    await Promise.all(retainedApprovals.map(({ id, approval, securityRevision }) => {
      const current = () => !approval.dnsChanged && !extraConfigError && (extraSecurityRevisions.get(id) || 0) === securityRevision
      return current() ? approvalStore.save(id, { version: 1, ...approval.identity, addresses: approval.addresses }, current) : false
    }))
    await waitForAllApprovalRevocations()
  }) : Promise.resolve()
  if (smoke && smokeQuitApprovalsHook) void saveApprovals.then(smokeQuitApprovalsHook, smokeQuitApprovalsHook)
  void Promise.allSettled([saving, historySaving, extraReloadTail, displayStore.pending(), saveApprovals, approvalStore.pending(), networkGuard.pending()]).then(async results => {
    let approvalFailed = results[4].status === 'rejected'
    if (!approvalFailed && persistentApprovals) {
      try { await waitForAllApprovalRevocations() } catch { approvalFailed = true }
    }
    if (approvalFailed) {
      shutdownStarted = false
      publish()
      const options = { type: 'error', message: '无法安全保存供应商授权，应用未退出', detail: '请修复用户数据目录权限，重试撤销或授权后再退出。' }
      if (win && !win.isDestroyed()) {
        show()
        await dialog.showMessageBox(win, options)
        scheduleNextRefresh()
      } else await dialog.showMessageBox(options)
      return
    }
    quitting = true
    tray?.destroy()
    if (smoke) app.exit(process.exitCode || 0)
    else app.quit()
  })
})
