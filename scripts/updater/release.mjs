import { createHash, createPublicKey, verify } from 'node:crypto'
import { lstatSync, readFileSync, readdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { deepStrictEqual, ok } from 'node:assert/strict'

export const repo = 'Moyf/quota-deck'
export const stable = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/
export function newer(version, previous) {
  ok(stable.test(version) && stable.test(previous), 'Expected stable versions')
  const before = previous.split('.').map(BigInt)
  for (const [i, value] of version.split('.').map(BigInt).entries()) {
    if (value !== before[i]) return value > before[i]
  }
  return false
}

export function files(version) {
  ok(stable.test(version), 'Expected a stable release')
  const prefix = 'Quota-Deck-' + version + '-'
  return {
    'windows-x86_64': prefix + 'windows-x64-setup.exe',
    'windows-x86_64-portable': prefix + 'windows-x64-portable.exe',
    'darwin-aarch64': prefix + 'macos-arm64.app.tar.gz',
    'darwin-x86_64': prefix + 'macos-x64.app.tar.gz',
  }
}

function decode(str) {
  const buf = Buffer.from(str, 'base64')
  ok(buf.length && buf.toString('base64') === str, 'Invalid base64')
  return buf
}

export function parseKey(encoded) {
  const [label, data, ...extra] = decode(encoded).toString().trimEnd().split(/\r?\n/)
  const raw = decode(data)
  ok(label.startsWith('untrusted comment:') && !extra.length &&
    raw.length === 42 && raw.subarray(0, 2).toString() === 'Ed', 'Invalid Tauri public key')
  return {
    id: raw.subarray(2, 10),
    key: createPublicKey({format: 'jwk', key: {kty: 'OKP', crv: 'Ed25519', x: raw.subarray(10).toString('base64url')}}),
  }
}

// Tauri CLI 2.13 minisign "ED": Ed25519 over BLAKE2b-512 and a second
// signature over the raw signature + trusted comment (including file/version).
export function verifySignature(pub, name, version, signature, bytes) {
  const [label, data, comment, globalSig, ...extra] = decode(signature).toString().trimEnd().split(/\r?\n/)
  const raw = decode(data)
  ok(label.startsWith('untrusted comment:') && !extra.length && raw.length === 74 &&
    raw.subarray(0, 2).toString() === 'ED' && raw.subarray(2, 10).equals(pub.id), 'Wrong signing key or algorithm')
  const sig = raw.subarray(10)
  ok(/^trusted comment: timestamp:\d+\tfile:/.test(comment) &&
    comment.split('\t').slice(1).join('\t') === 'file:' + name + '\tversion:' + version, 'Wrong signed file or version')
  const signed = Buffer.concat([sig, Buffer.from(comment.slice('trusted comment: '.length))])
  ok(verify(null, signed, pub.key, decode(globalSig)), 'Invalid signed metadata')
  if (bytes !== undefined) {
    ok(verify(null, createHash('blake2b512').update(bytes).digest(), pub.key, sig), 'Invalid artifact signature')
  }
}

export function verifyPrevious(pub, version, manifest, assets) {
  ok(manifest.version === version)
  for (const [platform, name] of Object.entries(files(version))) {
    // A release that predates portable builds has neither the entry nor the EXE.
    if (platform === 'windows-x86_64-portable' && !Object.hasOwn(manifest.platforms, platform) &&
      !assets.some(asset => asset.name === name)) continue
    const signature = manifest.platforms[platform]?.signature
    ok(signature, 'Previous release missing signature for ' + platform)
    verifySignature(pub, name, version, signature)
  }
}

export function releaseNotes(changelog, version) {
  const sections = changelog.replaceAll('\r\n', '\n').split(/^## /m)
    .filter(section => section.startsWith('[' + version + '] - '))
  ok(sections.length === 1, 'Missing or duplicate changelog section')
  const notes = sections[0].split('\n').slice(1).join('\n').trim()
  ok(notes, 'Empty changelog section')
  return notes
}

function sha256(bytes) {
  return 'sha256:' + createHash('sha256').update(bytes).digest('hex')
}

export function prepare(dir, version, pub, notes, date) {
  const platforms = {}
  const names = Object.values(files(version))
  const archives = names.filter(name => name.endsWith('.app.tar.gz'))
  const assets = [...names, ...archives.map(name => name.replace(/\.app\.tar\.gz$/, '.dmg'))]
  const expected = [...assets, ...names.map(name => name + '.sig')]
  deepStrictEqual(readdirSync(dir).sort(), expected.sort(), 'Unexpected or missing release files')
  for (const name of expected) {
    const info = lstatSync(join(dir, name))
    ok(info.isFile() && info.size > 0, 'Expected a nonempty regular file: ' + name)
  }
  for (const [platform, name] of Object.entries(files(version))) {
    const signature = readFileSync(join(dir, name + '.sig'), 'utf8').trim()
    verifySignature(pub, name, version, signature, readFileSync(join(dir, name)))
    ok(lstatSync(join(dir, name)).size <= 128 * 1024 * 1024, 'Updater package exceeds client limit')
    platforms[platform] = {
      signature,
      url: 'https://github.com/' + repo + '/releases/download/v' + version + '/' + name,
    }
  }
  const manifest = { version, notes, pub_date: date.toISOString(), platforms }
  const json = JSON.stringify(manifest, null, 2) + '\n'
  ok(Buffer.byteLength(json) <= 256 * 1024, 'Manifest exceeds client limit')
  writeFileSync(join(dir, 'latest.json'), json, {flag:'wx'})
  return [...assets, 'latest.json'].map(name => {
    const bytes = readFileSync(join(dir, name))
    return { name, size: bytes.length, digest: sha256(bytes) }
  })
}

export function verifyDraft(draft, version, assets) {
  ok(draft.tag_name === 'v' + version && draft.draft === true && draft.prerelease === false)
  ok(draft.assets.length === assets.length, 'Unexpected asset count')
  for (const expected of assets) {
    const actual = draft.assets.find(asset => asset.name === expected.name)
    ok(actual?.state === 'uploaded' && actual.size === expected.size &&
      actual.digest === expected.digest, 'Missing or incorrect draft asset: ' + expected.name)
  }
}
