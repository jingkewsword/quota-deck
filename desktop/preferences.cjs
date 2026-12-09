'use strict'

const PROVIDER_IDS = ['glm', 'codex']
const CHART_HEIGHTS = { high: '高', medium: '中', low: '低', off: '关闭' }
const RATE_FORECAST_MODES = { off: '关闭预测', simple: '简单预测', daily: '均分预测', complex: '复杂预测' }

function applyRateForecast(preferences, update) {
  if (typeof update.rateForecastMode === 'string' && Object.hasOwn(RATE_FORECAST_MODES, update.rateForecastMode)) {
    preferences.rateForecastMode = update.rateForecastMode
  } else if (update.showRecommended === false) {
    preferences.rateForecastMode = 'off'
  } else if (typeof update.predictRate === 'boolean' || (update.showRecommended === true && preferences.rateForecastMode === 'off')) {
    preferences.rateForecastMode = 'simple'
  }
  preferences.showRecommended = preferences.rateForecastMode !== 'off'
  preferences.predictRate = preferences.rateForecastMode === 'simple' || preferences.rateForecastMode === 'complex'
}

const CHART_KEYS = ['balanceChart', 'rateChart']
const THEMES = { dark: '深色', light: '浅色', system: '跟随系统' }
// 至少显示一家：全关时回退为全部显示。
const MIN_VISIBLE_PROVIDERS = 1

const FONT_SIZES = {
  small: { label: '小', px: 13 },
  medium: { label: '中', px: 15 },
  large: { label: '大', px: 17 }
}

// 卡片背景不透明度档位：alpha 直接进 CSS rgb()。
const CARD_OPACITIES = {
  faint: { label: '较透明', alpha: 0.4 },
  light: { label: '淡', alpha: 0.6 },
  medium: { label: '中', alpha: 0.82 },
  high: { label: '浓', alpha: 0.9 },
  solid: { label: '不透明', alpha: 1 }
}

function normalizeOrder(value, ids = PROVIDER_IDS) {
  if (
    Array.isArray(value) &&
    value.length === ids.length &&
    ids.every((id) => value.includes(id))
  )
    return [...value]
  return [...ids]
}

function normalizeVisible(value, ids = PROVIDER_IDS) {
  if (Array.isArray(value) && value.length >= MIN_VISIBLE_PROVIDERS) {
    const wanted = ids.filter((id) => value.includes(id))
    if (wanted.length >= MIN_VISIBLE_PROVIDERS && wanted.length === value.length)
      return wanted
  }
  return [...ids]
}

// A config-hidden provider cannot satisfy the minimum. Keep the saved choice
// intact and temporarily display a built-in card until it becomes available.
function effectiveVisible(visible, extraProviders) {
  const hidden = new Set(extraProviders.filter(config => config.visible === false).map(config => config.id))
  const available = visible.filter(id => !hidden.has(id))
  return available.length ? available : [PROVIDER_IDS[0]]
}

function normalizePreferences(value, extraIds = []) {
  const ids = [...PROVIDER_IDS, ...extraIds]
  const preferences = {
    theme: 'dark',
    fontSize: 'medium',
    showMcp: false,
    codexDaily: true,
    balanceChart: 'off',
    rateChart: 'off',
    showForecast: true,
    showRecommended: true,
    rateForecastMode: 'simple',
    rateLogScale: false,
    predictRate: true,
    cardOpacity: 'medium',
    visible: [...ids],
    collapsed: { glm: false, codex: false },
    order: [...ids]
  }
  if (!value || typeof value !== 'object') return preferences
  if (typeof value.theme === 'string' && Object.hasOwn(THEMES, value.theme))
    preferences.theme = value.theme
  if (typeof value.fontSize === 'string' && FONT_SIZES[value.fontSize])
    preferences.fontSize = value.fontSize
  for (const key of CHART_KEYS) {
    if (Object.hasOwn(CHART_HEIGHTS, value[key])) preferences[key] = value[key]
  }
  for (const key of ['showForecast', 'rateLogScale']) {
    if (typeof value[key] === 'boolean') preferences[key] = value[key]
  }
  applyRateForecast(preferences, value)
  if (typeof value.showMcp === 'boolean') preferences.showMcp = value.showMcp
  if (typeof value.codexDaily === 'boolean') preferences.codexDaily = value.codexDaily
  if (typeof value.cardOpacity === 'string' && CARD_OPACITIES[value.cardOpacity])
    preferences.cardOpacity = value.cardOpacity
  // New providers become visible when upgrading an older saved layout.
  const savedVisible = Array.isArray(value.visible) ? value.visible.filter(id => ids.includes(id)) : ids
  const oldOrder = Array.isArray(value.order) ? value.order : []
  preferences.visible = normalizeVisible([...savedVisible, ...extraIds.filter(id => !oldOrder.includes(id))], ids)
  if (value.collapsed && typeof value.collapsed === 'object') {
    for (const id of ids) {
      if (typeof value.collapsed[id] === 'boolean') preferences.collapsed[id] = value.collapsed[id]
    }
  }
  const order = oldOrder.filter(id => ids.includes(id))
  preferences.order = normalizeOrder([...order, ...ids.filter(id => !order.includes(id))], ids)
  return preferences
}

// 局部合并：只接受合法字段，折叠允许单家更新，顺序必须是完整排列。
// 注意：局部更新（不含 order）必须保留现有顺序，不能回退默认值。
function applyPreferencesPatch(preferences, update, extraIds = []) {
  const ids = [...PROVIDER_IDS, ...extraIds]
  const next = normalizePreferences(preferences, extraIds)
  if (!update || typeof update !== 'object') return next
  if (typeof update.theme === 'string' && Object.hasOwn(THEMES, update.theme))
    next.theme = update.theme
  if (typeof update.fontSize === 'string' && FONT_SIZES[update.fontSize])
    next.fontSize = update.fontSize
  for (const key of CHART_KEYS) {
    if (Object.hasOwn(CHART_HEIGHTS, update[key])) next[key] = update[key]
  }
  for (const key of ['showForecast', 'rateLogScale']) {
    if (typeof update[key] === 'boolean') next[key] = update[key]
  }
  applyRateForecast(next, update)
  if (typeof update.showMcp === 'boolean') next.showMcp = update.showMcp
  if (typeof update.codexDaily === 'boolean') next.codexDaily = update.codexDaily
  if (typeof update.cardOpacity === 'string' && CARD_OPACITIES[update.cardOpacity])
    next.cardOpacity = update.cardOpacity
  // 显式带 visible 的更新才动显示集合；至少保留一家：想全关的更新被拒绝，
  // 保留更新前的集合（菜单项取消勾选后由回推状态自动恢复勾选）。
  if (Array.isArray(update.visible)) {
    const wanted = ids.filter((id) => update.visible.includes(id))
    if (wanted.length >= MIN_VISIBLE_PROVIDERS) next.visible = wanted
  }
  if (update.collapsed && typeof update.collapsed === 'object') {
    for (const id of ids) {
      if (typeof update.collapsed[id] === 'boolean') next.collapsed[id] = update.collapsed[id]
    }
  }
  // 只有显式带 order 的更新才动顺序；非法排列回退默认。
  if (Array.isArray(update.order)) next.order = normalizeOrder(update.order, ids)
  return next
}

module.exports = { CHART_HEIGHTS, RATE_FORECAST_MODES, PROVIDER_IDS, THEMES, FONT_SIZES, CARD_OPACITIES, normalizePreferences, applyPreferencesPatch, effectiveVisible }
