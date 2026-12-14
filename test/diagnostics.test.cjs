'use strict'

const { test } = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const os = require('node:os')
const { spawnSync } = require('node:child_process')
const { createDiagnostics, errorDetails } = require('../desktop/diagnostics.cjs')

function fixture(t) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'quota-diagnostics-'))
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }))
  const file = path.join(directory, 'diagnostics', 'runtime.jsonl')
  const read = () => fs.readFileSync(file, 'utf8').trim().split('\n').flatMap(line => {
    try { return [JSON.parse(line)] } catch { return [] }
  })
  return { directory, file, read }
}

test('正常退出、渲染进程退出和窗口隐藏是不同的固定事件', t => {
  const { directory, read } = fixture(t)
  const log = createDiagnostics(directory)
  log.start({ appVersion: '0.2.2', arch: 'x64' })
  log.write('window-hidden')
  log.write('renderer-exit', { surface: 'widget', reason: 'crashed', exitCode: -1 })
  log.finish(0)
  log.write('window-shown')
  createDiagnostics(directory).start({})
  assert.deepEqual(read().map(row => row.event), ['start', 'window-hidden', 'renderer-exit', 'exit', 'start'])
  assert.equal(read()[0].appVersion, '0.2.2')
  assert.equal(read()[2].exitCode, -1)
})

test('上次未写退出记录时，新启动能保留尾部并报告未确认退出', t => {
  const { directory, file, read } = fixture(t)
  createDiagnostics(directory).start({})
  fs.appendFileSync(file, '{"event":"refresh')
  const restarted = createDiagnostics(directory)
  restarted.start({})
  assert.deepEqual(read().map(row => row.event), ['start', 'start', 'previous-exit-unconfirmed'])
  assert.equal(read().at(-1).previousPid, process.pid)
})

test('只保留安全字段，不存原始文本、请求地址、凭据或个人路径', t => {
  const { directory, file, read } = fixture(t)
  const log = createDiagnostics(directory)
  const entry = path.join(directory, 'main.cjs')
  const error = { name: 'TypeError', stack: `TypeError: API KEY private-secret\n    at user (/private/file.js:4:5)\n    at safe (${entry}:14:8)` }
  const details = errorDetails(error, [entry])
  assert.deepEqual(details, { error: 'TypeError', source: 'main.cjs', line: 14 })
  log.write('main-uncaught', { ...details, message: error.stack, url: 'https://private.example', token: 'private-secret' })
  log.write('renderer-exit', { reason: 'private-secret', source: entry, type: 'private-secret' })
  assert.equal(read()[0].line, 14)
  assert.match(fs.readFileSync(file, 'utf8'), /main\.cjs/)
  assert.doesNotMatch(fs.readFileSync(file, 'utf8'), /private|secret|https:/)
})

test('只轮换两份有大小上限的日志；目录不可写不抛错', t => {
  const { directory, file } = fixture(t)
  const log = createDiagnostics(directory, { maxBytes: 240 })
  log.start({})
  for (let i = 0; i < 50; i++) log.write('refresh-complete', { elapsedMs: i, rssMiB: 99 })
  assert.deepEqual(fs.readdirSync(log.directory).sort(), ['runtime.jsonl', 'runtime.previous.jsonl'])
  for (const name of fs.readdirSync(log.directory)) assert.ok(fs.statSync(path.join(log.directory, name)).size <= 240)
  const bad = createDiagnostics(file)
  assert.doesNotThrow(() => bad.start({}))
  assert.doesNotThrow(() => bad.finish(0))
})

test('主进程异常监视器能同步留下记录且不拦截默认失败', t => {
  const { directory, read } = fixture(t)
  const modulePath = require.resolve('../desktop/diagnostics.cjs')
  const child = spawnSync(process.execPath, ['-e', `
    const { createDiagnostics } = require(${JSON.stringify(modulePath)})
    const log = createDiagnostics(${JSON.stringify(directory)})
    log.start({})
    process.on('uncaughtExceptionMonitor', (error, origin) => log.write('main-uncaught', { error: error.name, origin }, true))
    throw new TypeError('test-secret')
  `], { encoding: 'utf8' })
  assert.equal(child.status, 1)
  assert.match(child.stderr, /test-secret/)
  assert.equal(read().at(-1).origin, 'uncaughtException')
  assert.equal(read().at(-1).error, 'TypeError')
})
