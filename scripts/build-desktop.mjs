import fs from 'node:fs/promises'
import path from 'node:path'
import os from 'node:os'
import { fileURLToPath } from 'node:url'
import { createRequire } from 'node:module'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const require = createRequire(import.meta.url)
const portable = process.argv.includes('--portable')
const installer = process.argv.includes('--installer')
const zip = process.argv.includes('--zip')
if (zip && !portable) throw new Error('--zip currently only applies to --portable packaging')
if (portable && process.platform !== 'win32')
  throw new Error('Portable desktop packaging currently targets Windows only')
if (installer && (portable || !['win32', 'darwin'].includes(process.platform)))
  throw new Error('Installer packaging requires a native Windows or macOS runner')
const requestedOutput = process.argv.find((arg) => arg.startsWith('--output='))
const destination = requestedOutput
  ? path.resolve(root, requestedOutput.slice('--output='.length))
  : path.join(root, 'dist', 'desktop')
const pkg = JSON.parse(await fs.readFile(path.join(root, 'package.json'), 'utf8'))
const staging = installer ? await fs.mkdtemp(path.join(os.tmpdir(), 'quota-deck-installer-')) : null
const output = staging ?? (portable ? path.join(destination, 'resources', 'app') : path.join(destination, 'app'))
try {
  await stageApp()
  if (installer) await buildInstaller()
  else if (portable) {
    await buildPortable()
    if (zip) await zipPortable(pkg.version)
  } else console.log(`Desktop app: ${output}`)
} finally {
  if (staging) await fs.rm(staging, { recursive: true, force: true })
}

async function stageApp() {
  await fs.mkdir(path.join(output, 'desktop'), { recursive: true })
  await fs.mkdir(path.join(output, 'src'), { recursive: true })
  await fs.mkdir(path.join(output, 'assets'), { recursive: true })
  for (const icon of ['icon.png', 'icon.ico'])
    await fs.copyFile(path.join(root, 'assets', icon), path.join(output, 'assets', icon))
  for (const file of [
    'main.cjs',
    'collector.cjs',
    'preload.cjs',
    'report.cjs',
    'report-preload.cjs',
    'report.html',
    'report.js',
    'report.css',
    'settings-preload.cjs',
    'settings.html',
    'settings.js',
    'settings.css',
    'preferences.cjs',
    'bounded-key-file.cjs',
    'glm-key-store.cjs',
    'extra-key-store.cjs',
    'extra-approval-store.cjs',
    'extra-network-guard.cjs',
    'extra-request-identity.cjs',
    'glm-provider.cjs',
    'glm-example-versions.cjs',
    'extra-history.cjs',
    'extra-display-store.cjs',
    'history-scope.cjs',
    'glm-key-preload.cjs',
    'glm-key.html',
    'glm-key.css',
    'glm-key.js',
    'index.html',
    'renderer.js',
    'chart-view.js',
    'quota.css',
    'quota-format.js',
    'quota-history.cjs',
    'layout.js',
    'widget-fit.cjs',
    'startup-paths.cjs',
    'extra-example.cjs',
    'demo.cjs'
  ]) {
    await fs.copyFile(path.join(root, 'desktop', file), path.join(output, 'desktop', file))
  }
  await fs.copyFile(path.join(root, 'src', 'retry.cjs'), path.join(output, 'src', 'retry.cjs'))
  await fs.copyFile(path.join(root, 'src', 'quota.cjs'), path.join(output, 'src', 'quota.cjs'))
  await fs.copyFile(path.join(root, 'src', 'extra-providers.cjs'), path.join(output, 'src', 'extra-providers.cjs'))
  await fs.writeFile(
    path.join(output, 'package.json'),
    `${JSON.stringify(
      {
        name: pkg.name,
        productName: 'Quota Deck',
        version: pkg.version,
        description: pkg.description,
        main: 'desktop/main.cjs',
        type: 'commonjs',
        license: pkg.license
      },
      null,
      2
    )}\n`
  )
  await fs.copyFile(path.join(root, 'README.md'), path.join(output, 'README.md'))
  await fs.copyFile(path.join(root, 'LICENSE'), path.join(output, 'LICENSE'))
}

async function buildInstaller() {
  const { build } = await import('electron-builder')
  await build({
    projectDir: root,
    publish: 'never',
    config: {
      appId: 'io.github.moyf.quota-deck',
      productName: 'Quota Deck',
      electronVersion: pkg.devDependencies.electron,
      directories: { app: staging, output: requestedOutput ? destination : 'dist/installers' },
      artifactName: 'Quota-Deck-${version}-${os}-${arch}.${ext}',
      npmRebuild: false,
      win: { target: 'nsis', icon: path.join(root, 'assets', 'icon.ico') },
      nsis: { oneClick: false, perMachine: false, allowToChangeInstallationDirectory: true },
      mac: {
        target: 'dmg',
        icon: path.join(root, 'assets', 'icon.png'),
        category: 'public.app-category.utilities',
        identity: '-',
        hardenedRuntime: false,
        notarize: false
      }
    }
  })
}

async function buildPortable() {
  const runtime = path.dirname(require('electron'))
  await fs.cp(runtime, destination, { recursive: true })
  // 使用带应用图标的入口；打包目录不需要再保留一份 Electron 可执行文件。
  const { NtExecutable, NtExecutableResource, Data, Resource } = await import('resedit')
  const exe = NtExecutable.from(await fs.readFile(path.join(runtime, 'electron.exe')), { ignoreCert: true })
  const resources = NtExecutableResource.from(exe)
  const iconFile = Data.IconFile.from(await fs.readFile(path.join(output, 'assets', 'icon.ico')))
  const groups = Resource.IconGroupEntry.fromEntries(resources.entries)
  for (const { id, lang } of groups.length ? groups : [{ id: 101, lang: 1033 }]) {
    Resource.IconGroupEntry.replaceIconsForResource(resources.entries, id, lang, iconFile.icons.map(({ data }) => data))
  }
  resources.outputResource(exe)
  const executable = path.join(destination, 'Quota Deck.exe')
  await fs.writeFile(executable, Buffer.from(exe.generate()))
  await fs.unlink(path.join(destination, 'electron.exe'))
  console.log(`Portable desktop: ${executable}`)
}

// 绿色版压缩包：解压出一个「Quota Deck」文件夹，无需安装即可运行。
// 用 PowerShell Compress-Archive，路径经环境变量传入避免引号转义问题。
async function zipPortable(version) {
  const stagingRoot = path.join(destination, '..', 'portable-zip')
  const folder = path.join(stagingRoot, 'Quota Deck')
  await fs.rm(stagingRoot, { recursive: true, force: true })
  await fs.mkdir(folder, { recursive: true })
  await fs.cp(destination, folder, { recursive: true })
  const installers = path.join(root, 'dist', 'installers')
  await fs.mkdir(installers, { recursive: true })
  const zipPath = path.join(installers, `Quota-Deck-${version}-win-x64-portable.zip`)
  await new Promise((resolve, reject) => {
    const { spawn } = require('node:child_process')
    const child = spawn(
      'powershell.exe',
      [
        '-NoProfile',
        '-NonInteractive',
        '-Command',
        'Compress-Archive -LiteralPath $env:QUOTA_ZIP_SOURCE -DestinationPath $env:QUOTA_ZIP -CompressionLevel Optimal -Force'
      ],
      { stdio: 'inherit', env: { ...process.env, QUOTA_ZIP_SOURCE: folder, QUOTA_ZIP: zipPath } }
    )
    child.once('exit', (code) =>
      code === 0 ? resolve() : reject(new Error(`Compress-Archive exited with ${code}`))
    )
    child.once('error', reject)
  })
  await fs.rm(stagingRoot, { recursive: true, force: true })
  console.log(`Portable zip: ${zipPath}`)
}
