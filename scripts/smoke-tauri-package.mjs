import { spawn } from 'node:child_process'
import { mkdtempSync, mkdirSync, readFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

const binary = process.argv[2]
if (!binary) throw new Error('Pass the exact packaged executable')

const { version } = JSON.parse(readFileSync(new URL('../tauri-desktop/tauri.conf.json', import.meta.url), 'utf8'))
const scratch = mkdtempSync(join(tmpdir(), 'qd-package-smoke-'))
const profile = join(scratch, 'profile')
mkdirSync(profile)
const ready = join(profile, 'renderer-ready')
const env = {
  ...process.env,
  QUOTA_DECK_HOME_DIR: scratch,
  QUOTA_DECK_USER_DATA_DIR: profile,
  CODEX_HOME: join(scratch, 'codex'),
  WEBVIEW2_USER_DATA_FOLDER: join(scratch, 'webview'),
  QUOTA_DECK_SMOKE_READY_FILE: ready,
}
for (const key of ['GLM_API_KEY', 'OPENAI_API_KEY', 'CODEX_ACCESS_TOKEN']) delete env[key]

const portable = process.argv[3] === '--portable'
if (portable) env.QUOTA_DECK_PORTABLE_PROBE = '1'
else delete env.QUOTA_DECK_PORTABLE_PROBE
const child = spawn(resolve(binary), ['--smoke-test'], { env, stdio: 'inherit', windowsHide: true })
const watchdog = setTimeout(() => {
  console.error('Timed out waiting for packaged WebView to signal readiness')
  child.kill('SIGKILL')
  process.exitCode = 1
}, 45000)
child.once('error', error => {
  clearTimeout(watchdog)
  console.error(error.message)
  process.exitCode = 1
})
child.once('exit', (code, signal) => {
  clearTimeout(watchdog)
  if (signal || code !== 0) {
    console.error('Packaged app did not start successfully:', signal ?? code)
    process.exitCode = 1
    return
  }
  let proof
  try { proof = readFileSync(ready, 'utf8') } catch {}
  const expected = portable ? 'QUOTA_DECK_PORTABLE_READY ' : 'QUOTA_DECK_RENDERER_READY '
  if (proof !== expected + version) {
    console.error('Packaged renderer did not report readiness for version', version)
    process.exitCode = 1
    return
  }
  console.log('Packaged WebView reported readiness:', version)
})
