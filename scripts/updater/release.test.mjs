import test from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { tmpdir } from 'node:os'
import { fileURLToPath } from 'node:url'
import { newer, parseKey, prepare, releaseNotes, verifyDraft, verifyPrevious, verifySignature } from './release.mjs'

test('stable version ordering and unambiguous notes', () => {
  assert.equal(newer('0.10.0', '0.9.9'), true)
  assert.equal(newer('0.5.5', '0.5.5'), false)
  assert.equal(newer('0.5.4', '0.5.5'), false)
  for (const invalid of ['v0.5.6','0.5.6-beta','01.2.3','0.5.6+bad']) {
    assert.throws(() => newer(invalid, '0.5.5'))
  }
  const entry = '## [0.5.6] - 2026-12-16\r\n\r\n- 更新\r\n'
  assert.equal(releaseNotes(entry + '## [0.5.5] - 2026-12-15\nolder', '0.5.6'), '- 更新')
  assert.throws(() => releaseNotes(entry + entry, '0.5.6'))
  assert.throws(() => releaseNotes(entry, '1.0.0'))
  assert.throws(() => parseKey(''))
})

test('real Tauri CLI, disposable key, all four targets and complete draft', t => {
  const root = mkdtempSync(join(tmpdir(), 'qd-test-'))
  t.after(() => rmSync(root, {recursive:true, force:true}))
  const cli = fileURLToPath(new URL('./node_modules/@tauri-apps/cli/tauri.js', import.meta.url))
  const key = join(root, 'test.key')
  const run = (...args) => execFileSync(process.execPath, [cli, 'signer', ...args], {
    stdio:'ignore', env:{...process.env, TAURI_SIGNING_PRIVATE_KEY_PATH:key, TAURI_SIGNING_PRIVATE_KEY_PASSWORD:''},
  })
  run('generate','--ci','-p','','-w',key)
  const pub = parseKey(readFileSync(key + '.pub','utf8').trim())
  const win = 'Quota-Deck-0.5.6-windows-x64-setup.exe'
  const portable = 'Quota-Deck-0.5.6-windows-x64-portable.exe'
  const arm = 'Quota-Deck-0.5.6-macos-arm64.app.tar.gz'
  const intel = 'Quota-Deck-0.5.6-macos-x64.app.tar.gz'
  for (const name of [win,portable,arm,intel]) {
    writeFileSync(join(root,name), name)
    run('sign','--app-version','0.5.6',join(root,name))
  }
  for (const path of [key, key + '.pub']) rmSync(path)
  const sig = readFileSync(join(root,win + '.sig'),'utf8').trim()
  assert.throws(() => verifySignature(pub,win,'0.5.7',sig))
  assert.throws(() => verifySignature(pub,intel,'0.5.6',sig))
  assert.throws(() => verifySignature(pub,win,'0.5.6',sig, Buffer.from('modified')))
  assert.throws(() => verifySignature({...pub,id:Buffer.alloc(8)},win,'0.5.6',sig))
  const forged = Buffer.from(Buffer.from(sig,'base64').toString().replace('version:0.5.6','version:0.5.7')).toString('base64')
  assert.throws(() => verifySignature(pub,win,'0.5.7',forged), /metadata/)
  const generate = () => prepare(root,'0.5.6',pub,'更新',new Date('2026-12-16T00:00:00Z'))
  assert.throws(generate, /missing release files/)
  for (const name of [arm,intel]) writeFileSync(join(root,name.replace('.app.tar.gz','.dmg')),name)
  const assets = generate().map(asset => ({...asset,state:'uploaded'}))
  const manifest = JSON.parse(readFileSync(join(root,'latest.json')))
  assert.equal(assets.length,7)
  assert.equal(manifest.version,'0.5.6')
  assert.equal(manifest.pub_date,'2026-12-16T00:00:00.000Z')
  assert.equal(manifest.notes,'更新')
  const targets = {'darwin-aarch64':arm,'darwin-x86_64':intel,'windows-x86_64':win,'windows-x86_64-portable':portable}
  assert.deepEqual(Object.keys(manifest.platforms).sort(),Object.keys(targets))
  for (const [target, name] of Object.entries(targets)) {
    assert.equal(manifest.platforms[target].url,'https://github.com/Moyf/quota-deck/releases/download/v0.5.6/' + name)
    assert.equal(manifest.platforms[target].signature,readFileSync(join(root,name + '.sig'),'utf8').trim())
  }
  verifyPrevious(pub,'0.5.6',manifest,assets)
  const legacy = structuredClone(manifest)
  delete legacy.platforms['windows-x86_64-portable']
  const legacyAssets = assets.filter(asset => asset.name !== portable)
  verifyPrevious(pub,'0.5.6',legacy,legacyAssets)
  assert.throws(() => verifyPrevious(pub,'0.5.6',legacy,assets), /missing signature for windows-x86_64-portable/)
  delete legacy.platforms['windows-x86_64']
  assert.throws(() => verifyPrevious(pub,'0.5.6',legacy,legacyAssets), /missing signature for windows-x86_64$/)
  manifest.platforms['windows-x86_64-portable'].signature = sig
  assert.throws(() => verifyPrevious(pub,'0.5.6',manifest,assets), /Wrong signed file/)
  const draft = {tag_name:'v0.5.6',draft:true,prerelease:false,assets}
  verifyDraft(draft,'0.5.6',assets)
  assert.throws(() => verifyDraft({...draft,assets: assets.slice(1)},'0.5.6',assets))
  assert.throws(() => verifyDraft({...draft,assets: assets.map(a => ({...a,digest:'sha256:bad'}))},'0.5.6',assets))
})
