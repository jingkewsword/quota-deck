'use strict'

const fs = require('node:fs')
const path = require('node:path')

const MAX_BYTES = 256 * 1024
const EVENTS = new Set([
  'start', 'previous-exit-unconfirmed', 'ready', 'startup-failed',
  'refresh-start', 'refresh-complete', 'refresh-failed', 'main-uncaught',
  'renderer-exit', 'child-exit', 'renderer-unresponsive', 'renderer-responsive',
  'page-load-failed', 'preload-failed', 'renderer-error', 'window-hidden',
  'window-shown', 'tray-quit', 'quit-requested', 'quit-blocked', 'exit'
])
const ERRORS = new Set(['Error', 'TypeError', 'RangeError', 'SyntaxError', 'ReferenceError', 'URIError', 'AggregateError'])
const REASONS = new Set(['clean-exit', 'abnormal-exit', 'killed', 'crashed', 'oom', 'launch-failed', 'integrity-failure', 'memory-eviction'])
const PROCESSES = new Set(['Utility', 'Zygote', 'Sandbox helper', 'GPU', 'Pepper Plugin', 'Pepper Plugin Broker', 'Unknown'])
const SURFACES = new Set(['widget', 'key-dialog'])
const SOURCES = new Set(['main.cjs', 'renderer.js', 'preload.cjs', 'glm-key-preload.cjs', 'glm-key.js', 'quota.cjs', 'extra-providers.cjs'])

function createDiagnostics(userData, { maxBytes = MAX_BYTES } = {}) {
  const directory = path.join(userData, 'diagnostics')
  const file = path.join(directory, 'runtime.jsonl')
  const previousFile = path.join(directory, 'runtime.previous.jsonl')
  let finished = false
  let needsNewline = false

  // Never send raw errors, URLs, payloads, stack traces or provider identifiers to disk.
  function write(event, fields = {}, flush = false) {
    if (finished || !EVENTS.has(event)) return
    try {
      const row = { at: new Date().toISOString(), pid: process.pid, event }
      for (const [key, allowed] of Object.entries({
        error: ERRORS, reason: REASONS, type: PROCESSES, surface: SURFACES, source: SOURCES,
        mode: new Set(['app', 'demo', 'smoke']), platform: new Set(['win32', 'darwin', 'linux']),
        arch: new Set(['x64', 'arm64', 'ia32', 'arm']), origin: new Set(['uncaughtException', 'unhandledRejection'])
      })) {
        if (allowed.has(fields[key])) row[key] = fields[key]
      }
      for (const key of ['exitCode', 'systemErrorCode', 'line', 'elapsedMs', 'rssMiB', 'previousPid']) {
        if (Number.isSafeInteger(fields[key])) row[key] = fields[key]
      }
      for (const key of ['appVersion', 'electronVersion']) {
        if (typeof fields[key] === 'string' && /^\d{1,4}\.\d{1,4}\.\d{1,4}$/.test(fields[key])) row[key] = fields[key]
      }
      const line = JSON.stringify(row) + '\n'
      fs.mkdirSync(directory, { recursive: true, mode: 0o700 })
      const stat = fs.lstatSync(file, { throwIfNoEntry: false })
      if (stat && !stat.isFile()) return
      if (stat && stat.size + Buffer.byteLength(line) + Number(needsNewline) > maxBytes) {
        fs.rmSync(previousFile, { force: true })
        fs.renameSync(file, previousFile)
        needsNewline = false
      }
      fs.appendFileSync(file, (needsNewline ? '\n' : '') + line, { mode: 0o600, flush })
      needsNewline = false
    } catch {
      // Diagnostics are best effort and must not affect app startup, refresh or shutdown.
    }
  }

  function start(fields) {
    let last
    for (const candidate of [file, previousFile]) {
      try {
        const stat = fs.lstatSync(candidate)
        if (!stat.isFile() || stat.size > maxBytes) continue
        const content = fs.readFileSync(candidate, 'utf8')
        if (candidate === file) needsNewline = content.length > 0 && !content.endsWith('\n')
        for (const line of content.trimEnd().split('\n').reverse()) {
          try {
            const row = JSON.parse(line)
            if (!EVENTS.has(row?.event) || !Number.isSafeInteger(row.pid)) continue
            last = row
            break
          } catch { /* Ignore a partial final line. */ }
        }
        if (last) break
      } catch { /* First run or inaccessible logs. */ }
    }
    write('start', fields)
    // A missing exit marker can also mean forced shutdown, not necessarily a crash.
    if (last && last.event !== 'exit') write('previous-exit-unconfirmed', { previousPid: last.pid })
  }

  function finish(exitCode) {
    write('exit', { exitCode }, true)
    finished = true
  }

  return { directory, start, write, finish }
}

function errorDetails(error, entryFiles) {
  try {
    const result = { error: error?.name }
    const frames = typeof error?.stack === 'string' ? error.stack.split('\n').slice(1, 16) : []
    for (const frame of frames) {
      // Match only exact app source paths, never arbitrary paths or frame text.
      for (const file of entryFiles) {
        const index = frame.lastIndexOf(file + ':')
        if (index < 0 || !/[ (]/.test(frame[index - 1] || '')) continue
        const position = /^:(\d{1,8}):\d{1,8}\)?$/.exec(frame.slice(index + file.length))
        if (position) return { ...result, source: path.basename(file), line: Number(position[1]) }
      }
    }
    return result
  } catch {
    return {}
  }
}

module.exports = { createDiagnostics, errorDetails }
