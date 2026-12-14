'use strict'

const api = window.settings
const content = document.querySelector('main')
const tabs = document.querySelectorAll('nav button')
let page = 'general'
let model

function element(tag, className, text) {
  const node = document.createElement(tag)
  node.className = className
  if (text !== undefined) node.textContent = text
  return node
}

function group(title) {
  const section = element('section', 'group')
  if (title) section.append(element('h2', '', title))
  const panel = element('div', 'panel')
  section.append(panel)
  content.append(section)
  return panel
}

function action(item, label = item.label) {
  const button = element('button', 'action', label)
  button.disabled = !item.enabled
  button.dataset.key = item.key
  return button
}

function toggle(item) {
  const row = action(item)
  row.className = 'row toggle'
  row.setAttribute('role', 'switch')
  row.setAttribute('aria-checked', String(item.checked))
  row.append(element('span', 'switch'))
  return row
}

function choices(title, items) {
  const row = element('div', 'row')
  row.append(element('span', '', title))
  const options = element('div', 'choices')
  options.setAttribute('role', 'group')
  options.setAttribute('aria-label', title)
  for (const item of items) {
    const button = action(item)
    button.className = 'option'
    button.setAttribute('aria-pressed', String(item.checked))
    button.setAttribute('aria-label', item.label)
    options.append(button)
  }
  row.append(options)
  return row
}

function rangeControl(key, spec, label = spec.label) {
  const { min, max, sliderMax = max, unit, step = 1 } = spec
  const section = Object.hasOwn(model.tuningRanges, key) ? 'tuning' : 'appearance'
  const row = element('div', 'row range-control')
  const slider = element('input', 'slider')
  const field = element('input', 'amount')
  slider.type = 'range'
  field.type = 'number'
  field.id = key
  const caption = element('span', '', label)
  if (spec.hint) caption.title = spec.hint
  for (const input of [slider, field]) {
    input.step = step
    input.setAttribute('aria-label', label + '（' + unit + '）')
    if (spec.hint) input.setAttribute('aria-description', spec.hint)
  }
  const box = element('label', 'value-box')
  box.append(field, element('span', '', unit))
  const reset = document.querySelector('#reset-parameter').content.firstElementChild.cloneNode(true)
  reset.setAttribute('aria-label', '重置' + label)
  reset.title = '恢复默认值 ' + spec.initial + ' ' + unit
  reset.addEventListener('click', () => {
    update(spec.initial)
    slider.focus({ preventScroll: true })
  })
  row.append(caption, reset, slider, box)

  function paint() {
    const value = model[section][key]
    slider.min = field.min = min
    field.max = max
    slider.max = sliderMax
    slider.value = Math.min(value, sliderMax)
    const fill = sliderMax > min ? (slider.valueAsNumber - min) / (sliderMax - min) * 100 : 100
    slider.style.setProperty('--fill', fill + '%')
    slider.setAttribute('aria-valuetext', value + unit)
    if (field.valueAsNumber !== value) field.value = value
    reset.hidden = value === spec.initial
  }

  function update(value) {
    if (model[section][key] === value) return
    model[section][key] = value
    paint()
    api.adjust(key, value)
  }
  paint()
  slider.addEventListener('input', () => update(slider.valueAsNumber))
  field.addEventListener('input', () => {
    if (field.value && field.validity.valid) update(field.valueAsNumber)
  })
  field.addEventListener('blur', () => {
    const value = field.valueAsNumber
    if (Number.isFinite(value)) {
      if (field.validity.valid) update(value)
      else if (sliderMax === max || value <= sliderMax) {
        // 仅对滑块覆盖的范围使用原生步长吸附，保留手动输入的更大值。
        slider.value = field.value
        update(slider.valueAsNumber)
      }
    }
    field.value = model[section][key]
  })
  field.addEventListener('keydown', event => {
    if (event.key === 'Enter') field.blur()
  })
  return row
}

function controls(panel, items) {
  for (const item of items) {
    if (item.type === 'checkbox') panel.append(toggle(item))
    else if (Object.hasOwn(model.ranges, item.id)) panel.append(rangeControl(item.id, model.ranges[item.id], item.label))
    else if (item.children) panel.append(choices(item.label, item.children))
    else if (!item.enabled && !item.id) panel.append(element('p', 'notice', item.label))
    else {
      const last = panel.lastElementChild
      const line = last?.classList.contains('actions') ? last : element('div', 'row actions')
      line.append(action(item))
      if (line !== last) panel.append(line)
    }
  }
}

function general(items) {
  const refresh = group('刷新')
  refresh.append(choices(items.interval.label, items.interval.children))
  const refreshButton = action(items.refresh, model.refreshing ? '刷新中…' : items.refresh.label)
  refreshButton.disabled = model.refreshing
  refresh.querySelector('.row').append(refreshButton)
  controls(group(items.appearance.label), items.appearance.children)
  controls(group(items.window.label), items.window.children)
  const notices = model.items.filter(item => !item.id && !item.enabled)
  for (const item of notices) content.append(element('p', 'notice', item.label))
  const actions = element('div', 'app-actions')
  actions.append(action(items.hide), action(items.quit))
  content.append(actions)
}

let chartPage = 'display'

function chartEnabled(chart) {
  return !chart.children.find(item => item.id === 'off').checked
}

function chartParameters(items) {
  function parameters(title, keys) {
    const panel = group(title)
    for (const key of keys) panel.append(rangeControl(key, model.tuningRanges[key]))
  }

  parameters('通用', ['gapFactor'])
  if (chartEnabled(items.balanceChart) && items.balanceChart.children.find(item => item.id === 'showForecast').checked) {
    parameters('余额预测线', ['forecastHours'])
  }
  if (!chartEnabled(items.rateChart)) return
  parameters('消耗速率线', ['rateRadius', 'smoothMinutes'])
  const modes = items.rateChart.children.find(item => item.id === 'rateMode').children
  if (modes.some(mode => mode.id === 'advanced' && mode.checked)) {
    parameters('消耗预测线', ['historyDays', 'sigmaMinutes', 'halfLifeDays'])
  }
}

function charts(items) {
  const toolbar = element('div', 'chart-toolbar')
  const pages = element('div', 'choices')
  for (const [id, label] of [['display', '图表显示'], ['tuning', '计算参数']]) {
    const button = element('button', 'option', label)
    button.setAttribute('aria-pressed', String(chartPage === id))
    button.addEventListener('click', () => {
      chartPage = id
      api.navigate(page, chartPage)
      content.scrollTop = 0
      render(model)
    })
    pages.append(button)
  }
  toolbar.append(pages)
  content.append(toolbar)
  if (chartPage === 'tuning') {
    const reset = element('button', 'action', '全部重置')
    reset.addEventListener('click', () => api.resetTuning())
    toolbar.append(reset)
    chartParameters(items)
    return
  }
  for (const chart of [items.balanceChart, items.rateChart]) {
    const panel = group(chart.label)
    panel.append(choices('图表高度', chart.children.filter(item => item.type === 'radio').reverse()))
    if (chartEnabled(chart)) controls(panel, chart.children.filter(item => item.type !== 'radio'))
  }
  // Codex 的显隐与供应商列表共用同一个开关。
  controls(group('OpenAI Codex'), items.codex.children.filter(item => item.id !== 'codexVisible'))
}

function providers(items) {
  const extras = items.extra?.children ?? []
  const config = extras.find(item => item.id === 'openConfig')
  const heading = element('h2', '', items.visible.label)
  if (config) heading.append(action(config))
  content.append(heading)
  const visibleCount = items.visible.children.filter(item => item.checked).length
  for (const provider of items.visible.children) {
    const id = provider.id.slice('visible-'.length)
    const status = model.statuses[id]
    const options = extras.find(item => item.id === 'provider-' + id)?.children ?? []
    const panel = group()
    const row = toggle(provider)
    if (provider.checked && visibleCount === 1) {
      row.disabled = true
      row.title = '至少保留一个供应商'
    }
    const info = element('div', 'row provider-info')
    const indicator = element('span', 'status ' + status.kind, status.text)
    indicator.setAttribute('role', 'status')
    info.append(indicator)
    if (status.updated) info.append(element('span', 'updated', status.updated + ' 已更新'))
    panel.append(row, info)
    const actions = element('div', 'actions')
    const isConnection = item => item.id === 'configure' || item.id === 'test'
    for (const item of options.filter(isConnection)) actions.append(action(item))
    if (actions.childElementCount) info.append(actions)
    controls(panel, options.filter(item => !isConnection(item)))
  }
}

function about() {
  content.append(document.querySelector('#about').content.cloneNode(true))
  document.querySelector('#version').textContent = '版本 ' + model.version
  document.querySelector('#github').href = model.repositoryUrl
}

function render(next) {
  if (!model) {
    page = next.page
    chartPage = next.chartPage
  }
  for (const tab of tabs) tab.setAttribute('aria-pressed', String(tab.dataset.page === page))
  model = next
  document.body.dataset.theme = model.theme
  const selected = document.activeElement.dataset.key
  const scroll = content.scrollTop
  content.replaceChildren()
  const items = Object.fromEntries(model.items.filter(item => item.id).map(item => [item.id, item]))
  const pages = { general, charts, providers, about }
  pages[page](items)
  content.scrollTop = scroll
  if (selected) {
    const button = Array.from(content.querySelectorAll('button')).find(item => item.dataset.key === selected)
    button?.focus({ preventScroll: true })
  }
}

for (const tab of tabs) {
  tab.addEventListener('click', () => {
    if (!model || page === tab.dataset.page) return
    page = tab.dataset.page
    api.navigate(page, chartPage)
    content.scrollTop = 0
    render(model)
  })
}
content.addEventListener('click', event => {
  const link = event.target.closest('[data-destination]')
  if (link) {
    event.preventDefault()
    api.open(link.dataset.destination)
    return
  }
  const button = event.target.closest('button[data-key]')
  if (button && !button.disabled) api.select(button.dataset.key)
})
document.querySelector('#close').addEventListener('click', () => api.close())
window.addEventListener('keydown', event => {
  if (event.key === 'Escape') api.close()
})
// 自动刷新时保留正在拖动的滑块和未输入完的数字。
api.subscribe(next => {
  if (document.activeElement.matches('.range-control input') && document.hasFocus()) {
    model = next
    return
  }
  render(next)
})
api.read().then(initial => { if (!model) render(initial) })
