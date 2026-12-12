'use strict'

const { invoke } = window.__TAURI__.core
const button = document.querySelector('button')
const statusLine = document.querySelector('output')
const main = document.querySelector('main')
const columns = ['日期', '', '实耗', '每小时均耗']
const percent = n => n.toFixed(2) + '%'
let report = [], generation = 0, saving = false

function formatSection({ title, range, days }) {
  const measured = days.filter(d => d.used != null)
  const peak = Math.max(0, ...measured.map(d => d.used))
  const total = measured.length
    ? '实耗合计 ' + percent(measured.reduce((sum, d) => sum + d.used, 0))
    : '暂无连续采样'
  const rows = days.map(({ date, used, rate }) => used == null
    ? [date, null, '无记录', '—']
    : [date, peak ? used / peak : 0, percent(used), percent(rate)])
  return { title, range, total, rows }
}

function append(parent, tag, text = '') {
  const el = document.createElement(tag)
  el.textContent = text
  parent.append(el)
  return el
}

function render({ title, range, total, rows }) {
  const card = append(main, 'section')
  append(append(card, 'h2', title), 'strong', total)
  append(card, 'p', range)
  const table = append(card, 'table')
  const header = table.createTHead().insertRow()
  for (const column of columns) append(header, 'th', column)
  const body = table.createTBody()
  for (const [date, fraction, used, rate] of rows) {
    const row = body.insertRow()
    append(row, 'td', date)
    const track = append(row, 'td')
    if (fraction == null) row.className = 'missing'
    else {
      const bar = append(track, 'span')
      bar.className = 'bar'
      append(bar, 'span').style.width = fraction * 100 + '%'
    }
    append(row, 'td', used)
    append(row, 'td', rate)
  }
}

// Draw all rows from the same formatted snapshot, independent of viewport and scroll position.
async function png(sections) {
  const width = 660
  const height = sections.reduce((h, s) => h + 128 + s.rows.length * 32, 132)
  const scale = Math.min(2, 16000 / height)
  if (scale < 1) throw Error('周报过长，无法保存为单张图片。')
  const canvas = document.createElement('canvas')
  canvas.width = Math.ceil(width * scale)
  canvas.height = Math.ceil(height * scale)
  const ctx = canvas.getContext('2d')
  ctx.scale(scale, scale)
  const ink = '#151d2c', muted = '#526174', green = '#087853'
  function text(value, x, y, color = ink, size = 14, align = 'left', maxWidth = 610) {
    ctx.fillStyle = color
    ctx.textAlign = align
    ctx.font = (size > 14 ? '600 ' : '') + size + 'px "Segoe UI","Microsoft YaHei",sans-serif'
    ctx.fillText(value, x, y, maxWidth)
  }
  ctx.fillStyle = '#f0f3f6'
  ctx.fillRect(0, 0, width, height)
  text(document.querySelector('h1').textContent, 24, 43, ink, 24)
  document.querySelectorAll('header p').forEach((p, i) => text(p.textContent, 24, 72 + i * 22, muted, 13))
  let y = 116
  for (const { title, range, total, rows } of sections) {
    ctx.fillStyle = '#fff'
    ctx.fillRect(20, y, 620, 112 + rows.length * 32)
    text(title, 40, y + 32, ink, 17, 'left', 350)
    text(total, 620, y + 32, green, 16, 'right', 220)
    text(range, 40, y + 56, muted, 13)
    text(columns[0], 40, y + 86, muted, 13)
    text(columns[2], 500, y + 86, muted, 13, 'right')
    text(columns[3], 620, y + 86, muted, 13, 'right')
    y += 118
    for (const [date, fraction, used, rate] of rows) {
      const color = fraction == null ? muted : ink
      text(date, 40, y, color)
      if (fraction != null) {
        ctx.fillStyle = '#e1e7ed'
        ctx.fillRect(110, y - 9, 270, 7)
        ctx.fillStyle = green
        ctx.fillRect(110, y - 9, 270 * fraction, 7)
      }
      text(used, 500, y, color, 14, 'right', 115)
      text(rate, 620, y, color, 14, 'right', 115)
      y += 32
    }
    y += 10
  }
  const blob = await new Promise(resolve => canvas.toBlob(resolve, 'image/png'))
  if (!blob) throw Error('无法生成 PNG 图片')
  return new Uint8Array(await blob.arrayBuffer())
}

button.addEventListener('click', async () => {
  const current = generation
  saving = button.disabled = true
  statusLine.textContent = '保存中…'
  try {
    const bytes = await png(report)
    if (current !== generation) return
    const saved = await invoke('save_weekly_png', bytes)
    if (current === generation) statusLine.textContent = saved ? '已保存 PNG' : '已取消保存'
  } catch (error) {
    if (current === generation) statusLine.textContent = String(error)
  } finally {
    saving = false
    button.disabled = !report.length
  }
})

window.loadReport = async ({ light, intervalMinutes, weighted }) => {
  const current = ++generation
  document.documentElement.classList.toggle('light', light)
  report = []
  main.replaceChildren()
  button.disabled = true
  statusLine.textContent = '正在计算周报…'
  try {
    const data = await invoke('weekly_report_data', { intervalMinutes, weighted })
    if (current !== generation) return
    report = data.map(formatSection)
    report.forEach(render)
    statusLine.textContent = report.length ? '' : '缺少有效的 Codex 窗口时间，无法定位上周。'
    button.disabled = !report.length || saving
  } catch (error) {
    if (current === generation) statusLine.textContent = String(error)
  }
}
window.loadReport(window.reportPreferences)
