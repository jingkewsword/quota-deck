// Only run after protected release approval. The signer has already exited.
import { execFileSync } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
import { ok } from 'node:assert/strict'
import { newer, parseKey, prepare, releaseNotes, repo, verifyDraft, verifyPrevious } from './release.mjs'

const {GITHUB_REF_NAME: tag, GITHUB_REPOSITORY, GITHUB_EVENT_NAME, GITHUB_REF_PROTECTED,
  QUOTA_DECK_UPDATER_PUBLIC_KEY: key} = process.env
const version = JSON.parse(readFileSync('tauri-desktop/tauri.conf.json')).version
ok(GITHUB_REPOSITORY === repo && GITHUB_EVENT_NAME === 'push' &&
  GITHUB_REF_PROTECTED === 'true' && tag === 'v' + version, 'Not an authorized tag')
const pub = parseKey(key)
const gh = (...args) => execFileSync('gh', args, {encoding: 'utf8'})
const api = path => JSON.parse(gh('api', 'repos/' + repo + '/releases/' + path))
const notes = releaseNotes(readFileSync('CHANGELOG.md', 'utf8'), version)
const assets = prepare('packages', version, pub, notes, new Date())
writeFileSync('release-notes.md', notes)

function checkPrevious() {
  const previous = api('latest')
  const before = previous.tag_name.slice(1)
  ok(previous.tag_name.startsWith('v') && newer(version, before), 'Refusing to regress latest')
  // Bootstrap from the last manual-only release. Later releases must still
  // authenticate the previous release, even after a repository variable edit.
  if (before === '0.5.5') return
  const metadata = previous.assets.find(a => a.name === 'latest.json')
  ok(metadata?.state === 'uploaded', 'Previous release missing updater manifest')
  const old = JSON.parse(gh('api', 'repos/' + repo + '/releases/assets/' + metadata.id,
    '-H', 'Accept: application/octet-stream'))
  verifyPrevious(pub, before, old, previous.assets)
}

checkPrevious()
gh('release', 'create', tag, '--repo', repo, '--draft', '--verify-tag',
  '--title', 'Quota Deck ' + tag, '--notes-file', 'release-notes.md',
  ...assets.map(a => 'packages/' + a.name))
const id = gh('release', 'view', tag, '--repo', repo, '--json', 'apiUrl', '--jq', '.apiUrl').trim().split('/').at(-1)
ok(/^\d+$/.test(id))
checkPrevious()
verifyDraft(api(id), version, assets)
gh('api', '--method', 'PATCH', 'repos/' + repo + '/releases/' + id,
  '-F', 'draft=false', '-f', 'make_latest=true')
