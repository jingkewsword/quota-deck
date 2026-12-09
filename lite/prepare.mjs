import { copyFile, mkdir, readFile, writeFile } from 'node:fs/promises'
const asset = (name) => new URL('../desktop/' + name, import.meta.url)
const out = (name = '') => new URL('./dist/' + name, import.meta.url)
await mkdir(out(), { recursive: true })
for (const file of ['quota-format.js', 'quota.css', 'renderer.js']) await copyFile(asset(file), out(file))
for (const file of ['bridge.js', 'lite.css']) await copyFile(new URL(file, import.meta.url), out(file))
let html = await readFile(asset('index.html'), 'utf8')
html = html
  .replace(/\s*<meta http-equiv="Content-Security-Policy"[^>]*>/, '')
  .replace('</head>', '  <link rel="stylesheet" href="lite.css">\n</head>')
  .replace('<script src="renderer.js">', '<script src="bridge.js"></script>\n  <script src="renderer.js">')
if (!html.includes('src="bridge.js"') || !html.includes('href="lite.css"')) throw Error('Widget HTML changed; update lite/prepare.mjs.')
await writeFile(out('index.html'), html)
