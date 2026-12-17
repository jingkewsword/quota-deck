import { readFileSync } from 'node:fs'

const read = path => readFileSync(new URL(path, import.meta.url), 'utf8')
const root = JSON.parse(read('../package.json'))
const tauri = JSON.parse(read('../tauri-desktop/tauri.conf.json'))
const mac = JSON.parse(read('../tauri-desktop/tauri.macos.conf.json'))
if (tauri.productName !== 'Quota Deck' || (mac.productName ?? tauri.productName) !== 'Quota Deck' ||
    tauri.identifier !== 'io.github.moyf.quota-deck-rust' || (mac.identifier ?? tauri.identifier) !== tauri.identifier) {
  throw new Error('Unexpected product name or profile identifier')
}
const manifest = /^\[package\]\r?\nname = "quota-deck-tauri"\r?\nversion = "([^"]+)"/m
const lock = /^\[\[package\]\]\r?\nname = "quota-deck-tauri"\r?\nversion = "([^"]+)"/m
const versions = [
  root.version,
  tauri.version,
  manifest.exec(read('../tauri-desktop/Cargo.toml'))?.[1],
  lock.exec(read('../tauri-desktop/Cargo.lock'))?.[1],
]
if (!versions[0] || versions.some(v => v !== versions[0])) {
  throw new Error('Release versions disagree: ' + JSON.stringify(versions))
}
if (process.env.GITHUB_REF_TYPE === 'tag' && process.env.GITHUB_REF_NAME !== 'v' + root.version) {
  throw new Error('Release tag does not match package version')
}
console.log('Release version: ' + root.version)
