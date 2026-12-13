'use strict'

const PROVIDER_IDS = ['glm', 'codex']
const CHART_HEIGHTS = { high: '高', medium: '中', low: '低', off: '关闭' }
const DAILY_USAGE_MODES = { off: '关闭', percent: '%', rate: '% / h' }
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

const TUNING_RANGES = {
  gapFactor: { label: '离线判定', min: 1, max: 5, step: 0.1, initial: 1.5, unit: '倍', hint: '相邻记录超过采样间隔的这个倍数时断开。' },
  rateRadius: { label: '速率统计时长', min: 1, max: 180, initial: 30, unit: '分钟', hint: '每个时间点前后各取设定时长，按余额差计算速率。后方数据不足时取到最新采样，最新点只向前取。' },
  smoothMinutes: { label: '速率平滑窗口', min: 0, max: 240, initial: 20, unit: '分钟', hint: '居中加权平均的总时长，0 表示关闭。' },
  forecastHours: { label: '数据源', min: 1, max: 168, initial: 24, unit: '小时', hint: '余额回升后重新计时，历史不足时用已有时长。' },
  historyDays: { label: '历史回看时长', min: 1, max: 28, initial: 14, unit: '天', hint: '从最新采样向前取历史记录，按每天的本地时刻对齐。' },
  sigmaMinutes: { label: '平滑半径', min: 5, max: 360, initial: 90, unit: '分钟', hint: '高斯平滑的标准差，越大越平缓。午夜两侧的时段也会相互影响。' },
  halfLifeDays: { label: '历史权重半衰期', min: 0.5, max: 14, step: 0.5, initial: 3, unit: '天', hint: '每经过一段半衰期，历史记录的权重减半。' }
}

function normalizeTuning(values, previous = {}) {
  const result = {}
  for (const [key, { min, max, step = 1, initial }] of Object.entries(TUNING_RANGES)) {
    const value = values?.[key]
    const valid = Number.isFinite(value) && value >= min && value <= max &&
      Number.isInteger(value * (1 / step))
    result[key] = valid ? value : previous[key] ?? initial
  }
  return result
}

const APPEARANCE_RANGES = {
  fontSize: { min: 10, max: 28, initial: FONT_SIZES.medium.px, unit: 'px' },
  cardOpacity: { min: 0, max: 100, initial: Math.round(CARD_OPACITIES.medium.alpha * 100), unit: '%' }
}

function appearanceValues({ fontSize, cardOpacity }) {
  return {
    fontSize: typeof fontSize === 'number' ? fontSize : FONT_SIZES[fontSize].px,
    cardOpacity: typeof cardOpacity === 'number' ? cardOpacity : Math.round(CARD_OPACITIES[cardOpacity].alpha * 100)
  }
}

// 兼容旧版及托盘菜单的命名档位，自定义数值用整数像素或百分比保存。
function applyAppearance(target, update) {
  for (const [key, { min, max }] of Object.entries(APPEARANCE_RANGES)) {
    const value = update[key]
    const presets = key === 'fontSize' ? FONT_SIZES : CARD_OPACITIES
    if (typeof value === 'string' && Object.hasOwn(presets, value)) target[key] = value
    if (Number.isInteger(value) && value >= min && value <= max) target[key] = value
  }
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

function normalizeSettingsView(value) {
  const { x, y, width, height } = value?.bounds ?? {}
  const valid = [x, y, width, height].every(n => Number.isSafeInteger(n) && Math.abs(n) < 1e6)
  return {
    bounds: valid && width > 0 && height > 0 ? { x, y, width, height } : null,
    page: ['general', 'charts', 'providers', 'about'].includes(value?.page) ? value.page : 'general',
    chartPage: value?.chartPage === 'tuning' ? 'tuning' : 'display'
  }
}

function normalizePreferences(value, extraIds = []) {
  const ids = [...PROVIDER_IDS, ...extraIds]
  const preferences = {
    theme: 'dark',
    tuning: normalizeTuning(value?.tuning),
    fontSize: 'medium',
    showMcp: false,
    codexDaily: true,
    balanceChart: 'off',
    rateChart: 'off',
    showForecast: true,
    showRecommended: true,
    showLastWeek: false,
    untilExpiry: false,
    floatingFooter: true,
    dailyUsageMode: 'off',
    rateLogScale: false,
    predictRate: false,
    cardOpacity: 'medium',
    visible: [...ids],
    collapsed: { glm: false, codex: false },
    order: [...ids]
  }
  if (!value || typeof value !== 'object') return preferences
  if (typeof value.theme === 'string' && Object.hasOwn(THEMES, value.theme))
    preferences.theme = value.theme
  applyAppearance(preferences, value)
  for (const key of CHART_KEYS) {
    if (Object.hasOwn(CHART_HEIGHTS, value[key])) preferences[key] = value[key]
  }
  for (const key of ['showForecast', 'showRecommended', 'rateLogScale', 'predictRate', 'showLastWeek']) {
    if (typeof value[key] === 'boolean') preferences[key] = value[key]
  }
  if (Object.hasOwn(DAILY_USAGE_MODES, value.dailyUsageMode)) preferences.dailyUsageMode = value.dailyUsageMode
  else if (value.showDailyUsage === true) preferences.dailyUsageMode = 'percent'
  if (typeof value.showMcp === 'boolean') preferences.showMcp = value.showMcp
  for (const field of ['untilExpiry', 'floatingFooter']) {
    if (typeof value[field] === 'boolean') preferences[field] = value[field]
  }
  if (typeof value.codexDaily === 'boolean') preferences.codexDaily = value.codexDaily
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
  applyAppearance(next, update)
  if (update.tuning) next.tuning = normalizeTuning(update.tuning, next.tuning)
  for (const key of CHART_KEYS) {
    if (Object.hasOwn(CHART_HEIGHTS, update[key])) next[key] = update[key]
  }
  for (const key of ['showForecast', 'showRecommended', 'rateLogScale', 'predictRate', 'showLastWeek']) {
    if (typeof update[key] === 'boolean') next[key] = update[key]
  }
  if (Object.hasOwn(DAILY_USAGE_MODES, update.dailyUsageMode)) next.dailyUsageMode = update.dailyUsageMode
  if (typeof update.showMcp === 'boolean') next.showMcp = update.showMcp
  for (const field of ['untilExpiry', 'floatingFooter']) {
    if (typeof update[field] === 'boolean') next[field] = update[field]
  }
  if (typeof update.codexDaily === 'boolean') next.codexDaily = update.codexDaily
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

module.exports = { normalizeSettingsView, TUNING_RANGES, normalizeTuning, APPEARANCE_RANGES, appearanceValues, CHART_HEIGHTS, DAILY_USAGE_MODES, PROVIDER_IDS, THEMES, FONT_SIZES, CARD_OPACITIES, normalizePreferences, applyPreferencesPatch, effectiveVisible }
