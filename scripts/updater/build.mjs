import { execFileSync } from 'node:child_process'
import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parseKey } from './release.mjs'

const cli = fileURLToPath(new URL('./node_modules/@tauri-apps/cli/tauri.js', import.meta.url))
const run = (args, options = {}) => execFileSync(process.execPath, [cli, ...args], {stdio: 'inherit', ...options})
const key = process.env.QUOTA_DECK_UPDATER_PUBLIC_KEY
if (process.env.GITHUB_REF_TYPE === 'tag') parseKey(key)
else delete process.env.QUOTA_DECK_UPDATER_PUBLIC_KEY

// Compile first, without the CLI's packaging config. The finished executable
// trusts only the release public key compiled by Rust, never the scratch key.
if (process.argv[2] === '--portable') {
  if (process.platform !== 'win32') throw new Error('Portable builds require Windows')
  run(['build', '--ci', '--no-bundle', '--features', 'portable', '--', '--locked'])
  process.exit(0)
}
run(['build', '--ci', '--no-bundle', '--', '--locked'])
const scratch = mkdtempSync(join(tmpdir(), 'qd-bundle-'))
try {
  // CLI 2.13 requires signing when creating updater artifacts. --no-sign
  // would also disable ad-hoc Apple signing. Discard these .sig files; only
  // the protected publisher can sign the final, versioned asset names.
  const keyPath = join(scratch, 'bundle.key')
  run(['signer', 'generate', '--ci', '-p', '', '-w', keyPath], {stdio: 'ignore'})
  const config = {
    bundle: { createUpdaterArtifacts: true, targets: process.platform === 'darwin' ? ['app', 'dmg'] : ['nsis'] },
    plugins: { updater: { pubkey: readFileSync(keyPath + '.pub', 'utf8').trim() } },
  }
  run(['bundle', '--ci', '--config', JSON.stringify(config)], {
    env: {...process.env, TAURI_SIGNING_PRIVATE_KEY: keyPath, TAURI_SIGNING_PRIVATE_KEY_PASSWORD: ''},
  })
} finally {
  rmSync(scratch, {recursive:true, force:true})
}
