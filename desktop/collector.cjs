'use strict'

// Windows only. Electron's own single-instance lock excludes a second Electron.
// The Rust clients deny sharing on the same file. File existence is irrelevant.
const fs = require('node:fs/promises')
const net = require('node:net')
const path = require('node:path')
const { randomBytes, createHash, timingSafeEqual } = require('node:crypto')

const FOLLOW_MS = 30_000
const LIMIT = 256 * 1024
const FILE = 'quota-follow-v1'
const pipe = session => '\\\\.\\pipe\\quota-deck-v1-' + session.slice(0, 32)

// Same sorted JSON as rust-core. Never send the configuration itself.
function canonical(v) {
  if (Array.isArray(v)) return v.map(canonical)
  if (v && typeof v === 'object') return Object.fromEntries(Object.keys(v).sort().map(k => [k, canonical(v[k])]))
  return v
}
const revision = config => createHash('sha256').update(JSON.stringify(canonical(config))).digest('hex')
const number = n => Number.isFinite(n) ? n : null
function meter(w) {
  if (!Number.isFinite(w?.usedPercent) || w.usedPercent < 0 || w.usedPercent > 100) return null
  return { usedPercent:w.usedPercent, periodMs:number(w.periodMs), resetAt:number(w.resetAt) }
}

// Apply on both send and receive. In particular never copy response text,
// provider errors, arbitrary plan names, URLs, credentials or Codex records.
function display(p, glm, now) {
  if (!p?.data || p.stale || p.error != null || !Number.isSafeInteger(p.dataAt) || p.dataAt <= 0 ||
      p.dataAt > now || now - p.dataAt > 7200000) return null
  const d = p.data
  let data
  if (glm) {
    const tokenWindow = meter(d.tokenWindow)
    if (!tokenWindow) return null
    const level = typeof d.level === 'string' && /^(lite|pro|max|ultra|free|plus|standard)$/i.test(d.level) ? d.level : ''
    const others = (Array.isArray(d.others) ? d.others : []).slice(0,32).map(row => {
      const [type,label] = row?.type === 'MCP_LIMIT' ? ['MCP_LIMIT','MCP 调用配额']
        : row?.type === 'TIME_LIMIT' ? ['TIME_LIMIT','MCP 余额'] : ['OTHER','其他配额']
      return { type,label,current:number(row?.current),total:number(row?.total),remaining:number(row?.remaining) }
    })
    data = { tokenWindow,level,others }
  } else {
    const windows = (Array.isArray(d.windows) ? d.windows : []).slice(0,3)
      .filter(w => typeof w?.id === 'string' && w.id.length <= 80 && meter(w))
      .map(w => ({id:w.id,...meter(w)}))
    if (!windows.length) return null
    data = {windows}
  }
  return { data, dataAt:p.dataAt, error:null }
}

function encode(providers, sources, minutes, now = Date.now()) {
  const extra = Object.create(null)
  for (const config of sources) {
    if (config.visible === false) continue
    const provider = display(providers[config.id], false, now)
    if (provider) extra[config.id] = { revision:revision(config), provider }
  }
  return { v:1, minutes, glm:display(providers.glm,true,now), extra }
}
function decode(frame, sources, now = Date.now()) {
  if (frame?.v !== 1) frame = {}
  const minutes = Number.isInteger(frame.minutes) && frame.minutes >= 1 && frame.minutes <= 60 ? frame.minutes : 5
  const providers = {glm:display(frame.glm,true,now) || {data:null,error:'等待采集端提供 GLM 数据'}}
  for (const config of sources) {
    if (config.visible === false) continue
    const row = frame.extra?.[config.id]
    const p = row?.revision === revision(config) && display(row.provider,false,now)
    if (p && p.data.windows.every(w => config.slots.some(s => s.id === w.id))) {
      for (const w of p.data.windows) w.label = config.slots.find(s => s.id === w.id).label
      providers[config.id] = p
    } else providers[config.id] = {data:null,error:'等待采集端提供数据'}
  }
  return {providers, minutes, session:frame.session}
}

async function serve(dir, snapshot) {
  const session = randomBytes(32).toString('hex')
  const proof = Buffer.from(session.slice(32))
  const server = net.createServer(socket => {
    let input = Buffer.alloc(0)
    const timeout = setTimeout(() => socket.destroy(), 1500)
    socket.on('error', () => socket.destroy())
    socket.on('close', () => clearTimeout(timeout))
    function challenge(chunk) {
      if (input.length + chunk.length > proof.length) return socket.destroy()
      input = Buffer.concat([input,chunk])
      if (input.length < proof.length) return
      socket.off('data',challenge)
      if (!timingSafeEqual(input, proof)) return socket.destroy()
      const line = JSON.stringify(snapshot())
      if (Buffer.byteLength(line) > LIMIT) return socket.destroy()
      socket.once('data', () => socket.end())
      socket.write(line + '\n')
    }
    socket.on('data',challenge)
  })
  server.maxConnections = 8
  server.unref()
  await new Promise((resolve,reject) => {
    server.on('error',reject)
    server.listen(pipe(session), resolve)
  })
  try {
    // A crash can leave this inert token behind. Only the next lock owner
    // publishes a fresh one, and no quota or provider key goes to disk.
    const tmp = path.join(dir,'.quota-follow-' + session.slice(0,32))
    await fs.writeFile(tmp,session,{flag:'wx',mode:0o600})
    await fs.rename(tmp,path.join(dir,FILE))
    return server
  } catch (error) { server.close(); throw error }
}

async function receive(dir) {
  const file = await fs.open(path.join(dir,FILE),'r')
  const token = Buffer.alloc(65)
  try {
    if ((await file.read(token)).bytesRead !== 64) return null
  } finally { await file.close() }
  const session = token.subarray(0,64).toString('utf8')
  if (!/^[0-9a-f]{64}$/.test(session)) return null
  return new Promise(resolve => {
    const socket = net.createConnection(pipe(session))
    const timeout = setTimeout(() => socket.destroy(),1500)
    let bytes = Buffer.alloc(0)
    socket.on('connect', () => socket.write(session.slice(32)))
    socket.on('error', () => socket.destroy())
    socket.on('close', () => { clearTimeout(timeout); resolve(null) })
    socket.on('data', chunk => {
      if (bytes.length + chunk.length > LIMIT + 1) return socket.destroy()
      bytes = Buffer.concat([bytes,chunk])
      if (bytes.at(-1) === 10) {
        socket.end('.')
        try { resolve({...JSON.parse(bytes.toString('utf8')),session:session.slice(0,32)}) } catch { resolve(null) }
      }
    })
  })
}

function createCollector(dir, snapshot) {
  let handle, server
  const pollFile = path.join(dir, 'quota-last-poll-v1')
  let lastAt = 0
  let pending = Promise.resolve()
  return {
    get following() { return !handle },
    pending: () => pending,
    recordPoll(at, minutes) {
      if (!handle || at <= lastAt) return pending
      lastAt = at
      pending = pending.then(async () => {
        const tmp = pollFile + '.' + randomBytes(12).toString('hex')
        await fs.writeFile(tmp, JSON.stringify({ v: 1, at, minutes }), { flag: 'wx', mode: 0o600 })
        try { await fs.rename(tmp, pollFile) }
        finally { await fs.unlink(tmp).catch(() => {}) }
      }).catch(() => {}) // A missed hint never gives up our lock.
      return pending
    },
    async nextPoll(now = Date.now()) {
      if (!handle) return 0
      try {
        const file = await fs.open(pollFile, 'r')
        try {
          const buf = Buffer.alloc(1025)
          const { bytesRead } = await file.read(buf)
          if (bytesRead >= buf.length) return 0
          const { v, at, minutes } = JSON.parse(buf.toString('utf8', 0, bytesRead))
          if (v !== 1 || !Number.isSafeInteger(at) || at <= 0 || at > now ||
              !Number.isInteger(minutes) || minutes < 1 || minutes > 60) return 0
          const due = at + minutes * 60000
          return due > now ? due : 0
        } finally { await file.close() }
      } catch { return 0 }
    },
    async acquire() {
      if (!handle) {
        await fs.mkdir(dir,{recursive:true})
        try { handle = await fs.open(path.join(dir,'quota-collector.lock'),'a+') }
        catch (error) {
          if (error.code === 'EBUSY') return false
          throw error
        }
      }
      // Sharing failure cannot give anyone else permission to collect.
      if (!server?.listening) server = await serve(dir,snapshot).catch(() => null)
      return true
    },
    async read(sources) { return decode(await receive(dir).catch(() => null),sources) }
  }
}
// The account may change while the bounded history tail is being read.
// Only reuse an existing scope, and never pass the original row to the renderer.
async function codexHistory(file, identity, store, now = Date.now()) {
  const { loadSamples, HISTORY_MS } = require('./quota-history.cjs')
  const { codexWindowLabel } = require('../src/quota.cjs')
  const empty = { samples:[], provider:{data:null,error:'暂无可读取的 Codex 历史'} }
  try {
    const before = await identity()
    if (!before) return empty
    const scope = await store.forExistingAccount(before)
    if (typeof scope !== 'string' || !scope) return empty
    let provider
    const samples = await loadSamples(file,now-HISTORY_MS,now,scope,(row,points) => {
      if (provider && provider.dataAt > row.timestampMs) return
      const plan = row.data.planType
      const planType = typeof plan === 'string' && /^[a-z0-9_-]{1,32}$/i.test(plan) ? plan : ''
      const windows = points.map(({id,resetAt,periodMs,x}) => ({
        id,resetAt,periodMs,usedPercent:100-x,label:codexWindowLabel(id,planType,periodMs)
      }))
      const credits = Number.isSafeInteger(row.data.credits) && row.data.credits >= 0 ? row.data.credits : null
      const creditExpiries = (Array.isArray(row.data.creditExpiries) ? row.data.creditExpiries : [])
        .filter(v=>Number.isSafeInteger(v) || (typeof v==='string' && v.length<=35 && Number.isFinite(Date.parse(v)))).slice(0,100)
      provider = {data:{planType,windows,credits,creditExpiries},dataAt:row.timestampMs,error:null,stale:true}
    })
    const after = await identity()
    if (!provider || before.workspaceId !== after?.workspaceId || before.userId !== after?.userId) return empty
    return {samples,provider}
  } catch { return empty }
}
module.exports = { codexHistory, FOLLOW_MS, createCollector, encode, decode, revision }
