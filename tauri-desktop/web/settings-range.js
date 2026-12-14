// Slider and numeric input from hanekit #18 for older Electron pages.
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
