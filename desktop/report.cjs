'use strict'

const fs = require('node:fs/promises')
const path = require('node:path')
const { pathToFileURL } = require('node:url')
const { buildSeries, WEEK_MS } = require('./quota-history.cjs')
const { daySegments, dailyUsage, formatDateTime } = require('./quota-format.js')

const page = path.join(__dirname, 'report.html')
let reportWindow
let snapshot

function reportSections({ samples, windows, tuning }) {
  const latest = samples.at(-1)?.t
  // A reset can put the last point of one period and the first of the next at the same time.
  const selected = windows ?? new Map(samples.filter(p => p.t === latest).map(p => [p.id, p])).values()
  const sections = []
  for (const win of selected) {
    const { start, end, balance } = buildSeries(samples, win, false, true, tuning)
    if (!(end > start) || !Number.isFinite(new Date(start).getTime()) || !Number.isFinite(new Date(end).getTime())) continue
    const observed = new Map(dailyUsage(balance, start, end).map(day => [day.start, day]))
    const days = daySegments(end, WEEK_MS).map(({ label, start }) => {
      const day = observed.get(start)
      return { date: label, used: day?.used ?? null, rate: day?.rate ?? null }
    })
    sections.push({
      title: win.label || (win.periodMs === WEEK_MS ? '周窗口' : win.periodMs / 3600000 + 'h 窗口'),
      range: formatDateTime(start) + ' 至 ' + formatDateTime(end),
      days
    })
  }
  return sections
}

function validatePng(bytes, nativeImage) {
  if (!(bytes instanceof Uint8Array) || bytes.length > 16 * 1024 * 1024) throw Error('PNG 图片无效或过大')
  const png = Buffer.from(bytes)
  if (png.length < 45 || !png.subarray(0, 16).equals(Buffer.from('89504e470d0a1a0a0000000d49484452', 'hex')) ||
      !png.subarray(-12).equals(Buffer.from('0000000049454e44ae426082', 'hex')) ||
      png.readUInt32BE(16) > 1320 || png.readUInt32BE(20) > 16000) throw Error('PNG 图片无效或过大')
  const image = nativeImage.createFromBuffer(png)
  if (image.isEmpty()) throw Error('PNG 图片无效')
  return image.toPNG()
}

async function writePng(file, png) {
  if (path.extname(file).toLowerCase() !== '.png') throw Error('请使用 .png 扩展名')
  try {
    await fs.writeFile(file, png, { flag: 'wx', flush: true })
  } catch (error) {
    throw Error(error.code === 'EEXIST' ? '文件已存在，请换一个文件名' : 'PNG 写入失败，文件可能不完整')
  }
}

function updateWeeklyReport(options) {
  if (!reportWindow) return
  const next = { light: options.light, sections: reportSections(options) }
  if (JSON.stringify(next) === JSON.stringify(snapshot)) return
  snapshot = next
  reportWindow.webContents.send('weekly-report:data', snapshot)
}

function openWeeklyReport(options) {
  const { BrowserWindow, dialog, nativeImage } = require('electron')
  const { light, alwaysOnTop = false } = options
  snapshot = { light, sections: reportSections(options) }
  if (reportWindow) {
    reportWindow.setAlwaysOnTop(alwaysOnTop)
    if (reportWindow.isMinimized()) reportWindow.restore()
    if (!options.hidden) reportWindow.show()
    reportWindow.webContents.send('weekly-report:data', snapshot)
    return reportWindow
  }
  const win = reportWindow = new BrowserWindow({
    show: !options.hidden, width: 570, height: 680, minWidth: 410, minHeight: 300, useContentSize: true, alwaysOnTop,
    webPreferences: {
      preload: path.join(__dirname, 'report-preload.cjs'),
      contextIsolation: true, sandbox: true, nodeIntegration: false
    }
  })
  win.setMenu(null)
  win.on('closed', () => { reportWindow = snapshot = null })
  const contents = win.webContents
  contents.setWindowOpenHandler(() => ({ action: 'deny' }))
  contents.on('will-navigate', event => event.preventDefault())
  contents.on('did-finish-load', () => contents.send('weekly-report:data', snapshot))
  let saving = false
  contents.ipc.handle('weekly-report:save', async (event, bytes) => {
    if (saving || event.senderFrame !== contents.mainFrame || contents.getURL() !== pathToFileURL(page).href ||
        !snapshot?.sections.length) return false
    const current = snapshot
    saving = true
    try {
      const png = validatePng(bytes, nativeImage)
      const { canceled, filePath } = await dialog.showSaveDialog(win, {
        defaultPath: 'Codex-上周用量.png', filters: [{ name: 'PNG 图片', extensions: ['png'] }]
      })
      if (canceled || !filePath || snapshot !== current || win.isDestroyed()) return false
      await writePng(filePath, png)
      return true
    } finally {
      saving = false
    }
  })
  win.loadFile(page).catch(() => {
    if (!win.isDestroyed()) {
      win.destroy()
      if (!options.hidden) dialog.showErrorBox('Quota Deck', '无法打开周报')
    }
  })
  return win
}

function closeWeeklyReport() {
  reportWindow?.destroy()
}

module.exports = { openWeeklyReport, updateWeeklyReport, closeWeeklyReport, reportSections, validatePng, writePng }
