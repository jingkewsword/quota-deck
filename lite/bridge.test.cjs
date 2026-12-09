'use strict'
const test = require('node:test')
const assert = require('node:assert/strict')
const { readFileSync } = require('node:fs')
const { runInNewContext } = require('node:vm')
const script = readFileSync(require('node:path').join(__dirname, 'bridge.js'), 'utf8')

function fixture(invoke) {
  let connect
  const button = {
    addEventListener(name, handler) { if (name === 'click') connect = handler },
    focus() {}, setAttribute() {}, dataset: {},
  }
  const window = { __TAURI__: {
    core: { invoke },
    window: { getCurrentWindow: () => ({
      startDragging: () => invoke('move_widget'),
      startResizeDragging: edge => invoke('resize_widget', edge),
    }) }
  } }
  let made = 0
  runInNewContext(script, {
    window, structuredClone, clearTimeout, setTimeout: () => 1,
    document: {
      createElement: () => made++ === 0 ? button : { ...button, addEventListener() {} },
      querySelector: () => ({ prepend() {}, append() {} }),
    },
  })
  return { bridge: window.quotaDeck, connect, button }
}
const turn = () => new Promise(resolve => setImmediate(resolve))

test('opens and refreshes in synthetic mode without calling the backend', async () => {
  const { bridge } = fixture(() => assert.fail('demo contacted Rust'))
  const init = await bridge.state()
  assert.equal(init.demo, true)
  assert.equal(init.providers.codex.data.windows.length, 2)
  await bridge.refresh()
  assert.equal((await bridge.state()).providers.codex.data.windows[0].usedPercent, 22)
})

test('only queries on opt-in; failed refresh clears the previous sample', async () => {
  const calls = []
  const { bridge, connect } = fixture(async command => {
    calls.push(command)
    if (calls.length === 2) throw '登录已失效'
    return { planType: 'plus', windows: [] }
  })
  connect()
  await turn()
  assert.deepEqual(calls, ['read_quota'])
  assert.equal((await bridge.state()).providers.codex.data.planType, 'plus')
  await bridge.refresh()
  const provider = (await bridge.state()).providers.codex
  assert.equal(provider.data, null)
  assert.equal(provider.error, '登录已失效')
  connect()
  await turn()
  assert.equal((await bridge.state()).demo, true)
  assert.equal(calls.length, 2)
})

test('lock prevents movement and resize calls until unlocked', () => {
  const calls = []
  const { bridge } = fixture(async command => { calls.push(command) })
  bridge.lock(true)
  bridge.moveStart()
  bridge.gestureStep()
  bridge.resizeStart('n')
  assert.deepEqual(calls, [])
  bridge.lock(false)
  bridge.resizeStart('ne')
  assert.deepEqual(calls, ['resize_widget'])
})

test('clicking a title is kept distinct from a drag', () => {
  const calls = []
  const { bridge } = fixture(async command => { calls.push(command) })
  bridge.moveStart()
  bridge.gestureEnd()
  bridge.gestureStep()
  assert.deepEqual(calls, [])
  bridge.moveStart()
  bridge.gestureStep()
  bridge.gestureStep()
  assert.deepEqual(calls, ['move_widget'])
})
