// Leg-A harness: plays the host (PROTOCOL.md) for one render server, with no webview, for M2 over the
// wire and M3's server + transport share of the latency. Node 18+, no dependencies.
//
//   node leg-a.mjs --bin PATH [--size 1280x800] [--dpr 2] [--adapter auto] [--open FILE]
//                  [--case orbit|edit|idle|none] [--button secondary] [--moves 60] [--hz 120] [--idle-ms 60000] [--out DIR]
//                  [--policy REASON] (read-only from the start: `policy {readOnly: REASON}`)
//
// Prints one JSON summary on stdout: startup times, frames, bytes, per-stage medians from frame.timing,
// input→frame latency (p50/p95, by frame.inputSeq), frames/s during the drag, the camera and the
// design revision before/after (orbit), frames sent while idle (idle). Frames are acked at once.
import { spawn } from 'node:child_process'
import crypto from 'node:crypto'
import fs from 'node:fs'
import net from 'node:net'
import path from 'node:path'

const opt = { size: '1280x800', dpr: '1', adapter: 'auto', case: 'none', button: 'secondary', moves: '60', hz: '120', 'idle-ms': '60000' }
const argv = process.argv.slice(2)
for (let i = 0; i < argv.length; i += 2) opt[argv[i].replace(/^--/, '')] = argv[i + 1]
if (!opt.bin) {
  console.error('usage: node leg-a.mjs --bin PATH [...] (see the header)')
  process.exit(2)
}
const [W, H] = opt.size.split('x').map(Number)
const renderToken = crypto.randomBytes(32).toString('hex')
const controlToken = crypto.randomBytes(32).toString('hex')
const t0 = performance.now()
const now = () => performance.now() - t0
const marks = {}
const frames = []
const sentAt = new Map()
const notes = []
let sock, child, seq = 0, control

// ---- leg A framing: u32 LE envelope length, u32 LE header length, JSON header, payload ----
function send(obj) {
  const header = Buffer.from(JSON.stringify(obj))
  const out = Buffer.alloc(8 + header.length)
  out.writeUInt32LE(4 + header.length, 0)
  out.writeUInt32LE(header.length, 4)
  header.copy(out, 8)
  sock.write(out)
}
function reader(onMessage) {
  let buf = Buffer.alloc(0)
  return (chunk) => {
    buf = Buffer.concat([buf, chunk])
    while (buf.length >= 4) {
      const len = buf.readUInt32LE(0)
      if (buf.length < 4 + len) return
      const env = buf.subarray(4, 4 + len)
      const hlen = env.readUInt32LE(0)
      onMessage(JSON.parse(env.subarray(4, 4 + hlen).toString('utf8')), env.subarray(4 + hlen))
      buf = buf.subarray(4 + len)
    }
  }
}

// ---- the control channel (JSON lines, token on the first request) ----
function connectControl(port) {
  const s = net.connect(port, '127.0.0.1')
  const waiting = new Map()
  let id = 0, buf = '', first = true
  s.on('data', (d) => {
    buf += d
    for (let nl; (nl = buf.indexOf('\n')) >= 0; buf = buf.slice(nl + 1)) {
      const r = JSON.parse(buf.slice(0, nl))
      waiting.get(r.id)?.(r)
      waiting.delete(r.id)
    }
  })
  return (method, params = {}) =>
    new Promise((resolve) => {
      const req = { id: ++id, method, params }
      if (first) (req.token = controlToken), (first = false)
      waiting.set(req.id, resolve)
      s.write(JSON.stringify(req) + '\n')
    })
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
const mods = { alt: false, ctrl: false, shift: false, meta: false }
function input(events) {
  seq += 1
  sentAt.set(seq, now())
  send({ k: 'input', seq, events })
}

function onMessage(h, payload) {
  switch (h.k) {
    case 'hello': {
      marks.hello = now()
      const ok = h.v === 1 && crypto.timingSafeEqual(Buffer.from(h.token), Buffer.from(renderToken))
      notes.push(`hello: ${h.backend} ${h.adapter} software=${h.software} token=${ok}`)
      if (!ok) return send({ k: 'error', code: 'token', message: 'wrong token' })
      send({ k: 'policy', readOnly: opt.policy ?? null })
      send({ k: 'resize', w: W, h: H, dpr: Number(opt.dpr) })
      send({ k: 'visible', visible: true })
      return
    }
    case 'ready':
      marks.ready = now()
      marks.samples = h.samples
      control = connectControl(h.controlPort)
      runCase().catch((e) => notes.push(`case failed: ${e}`)).finally(stop)
      return
    case 'frame':
      marks.firstFrame ??= now()
      frames.push({ seq: h.seq, inputSeq: h.inputSeq, at: now(), bytes: payload.length, full: h.full, rects: h.rects.length, codecs: h.rects.map((r) => r.codec), timing: h.timing })
      send({ k: 'ack', seq: h.seq, decodeMs: 0 })
      if (opt.out && (h.seq === 1 || h.full)) {
        fs.mkdirSync(opt.out, { recursive: true })
        h.rects.forEach((r, i) => fs.writeFileSync(path.join(opt.out, `f${h.seq}-r${i}-${r.x}x${r.y}-${r.w}x${r.h}.${r.codec}`), payload.subarray(r.offset, r.offset + r.length)))
      }
      return
    case 'ask_save':
    case 'ask_open':
      notes.push(`${h.k} ${JSON.stringify(h)}: answered null`)
      return send({ k: 'answer', ask: h.ask, path: null })
    case 'bye':
      marks.bye = now()
      notes.push(`bye ${h.why} ${h.detail ?? ''}`)
      return
    default:
      notes.push(`${h.k} ${JSON.stringify(h).slice(0, 200)}`)
  }
}

async function openDesign() {
  if (!opt.open) return
  notes.push(`ui.file: ${JSON.stringify((await control('ui.file', { path: path.resolve(opt.open) })).ok)}`)
  for (let i = 0; i < 600; i++) {
    const r = await control('ui.inspect')
    if (r.ok && !r.result?.file_busy) break
    await sleep(100)
  }
  await control('ui.view', { view: 'fit' })
  await sleep(1000)
}

async function runCase() {
  await openDesign()
  if (opt.case === 'orbit') {
    const before = { camera: (await control('ui.camera')).result, revision: (await control('document.revision')).result }
    const [cx, cy] = [W / 2, H / 2]
    const n = Number(opt.moves)
    const gap = 1000 / Number(opt.hz)
    input([{ e: 'move', x: cx, y: cy }])
    await sleep(50)
    marks.dragFrom = now()
    marks.dragSeqFrom = seq + 1
    input([{ e: 'button', x: cx, y: cy, button: opt.button, pressed: true, mods }])
    for (let i = 1; i <= n; i++) {
      await sleep(gap)
      input([{ e: 'move', x: cx + (200 * i) / n, y: cy }])
    }
    input([{ e: 'button', x: cx + 200, y: cy, button: opt.button, pressed: false, mods }])
    marks.dragTo = now()
    await sleep(500)
    const after = { camera: (await control('ui.camera')).result, revision: (await control('document.revision')).result }
    marks.orbit = { before, after }
  } else if (opt.case === 'edit') {
    // Select the first body by its browser row (its handle from the running UI), then Delete:
    // the revision must move, or stay with --policy (and the body count with it).
    const state = async () => ({
      revision: (await control('document.revision')).result,
      bodies: (await control('document.inspect', { bodies: 'names', timeline: 'summary' })).result,
    })
    const before = await state()
    const rows = (await control('ui.handles', { prefix: 'row:' })).result ?? []
    // `bodies: "names"` lists plain names (docs/control-protocol.md, document.inspect).
    const first = before.bodies?.bodies?.[0]
    const name = typeof first === 'string' ? first : first?.name
    const row = rows.find((r) => r.name === `row:${name}`)
    if (!row) throw new Error(`no browser row for body ${name}`)
    input([{ e: 'focus', focused: true }, { e: 'move', x: row.x - 40, y: row.y }])
    await sleep(100)
    input([{ e: 'button', x: row.x - 40, y: row.y, button: 'primary', pressed: true, mods }])
    input([{ e: 'button', x: row.x - 40, y: row.y, button: 'primary', pressed: false, mods }])
    await sleep(500)
    const selected = (await control('document.inspect', { bodies: false, timeline: false })).result?.selection
    const key = (pressed) => ({ e: 'key', key: 'Delete', physical: 'Delete', pressed, repeat: false, mods })
    input([key(true)])
    input([key(false)])
    await sleep(3000)
    const after = await state()
    const status = (await control('ui.inspect')).result?.status
    const count = (s) => s.bodies?.bodies?.length
    const features = (s) => s.bodies?.timeline?.length
    marks.edit = {
      row,
      selected,
      before: { revision: before.revision, bodies: count(before), features: features(before) },
      after: { revision: after.revision, bodies: count(after), features: features(after) },
      status,
    }
  } else if (opt.case === 'idle') {
    await sleep(2000)
    const from = frames.length
    await sleep(Number(opt['idle-ms']))
    marks.idleFrames = frames.length - from
  }
}

function stop() {
  send({ k: 'stop', why: 'harness' })
  setTimeout(() => {
    notes.push('no exit within 6 s of stop: killed')
    child.kill()
  }, 6000).unref()
}

const pct = (xs, p) => (xs.length ? [...xs].sort((a, b) => a - b)[Math.min(xs.length - 1, Math.floor((p / 100) * xs.length))] : null)
function summary(code) {
  const stage = (k) => pct(frames.map((f) => f.timing[k]), 50)
  const drag = frames.filter((f) => marks.dragSeqFrom && f.inputSeq >= marks.dragSeqFrom && f.at >= marks.dragFrom)
  const latency = drag.map((f) => f.at - sentAt.get(f.inputSeq)).filter((x) => x >= 0)
  const span = drag.length > 1 ? (drag.at(-1).at - drag[0].at) / 1000 : 0
  return {
    exit: code,
    startupMs: { hello: marks.hello, ready: marks.ready, firstFrame: marks.firstFrame, bye: marks.bye },
    samples: marks.samples,
    frames: frames.length,
    bytes: { total: frames.reduce((a, f) => a + f.bytes, 0), p50: pct(frames.map((f) => f.bytes), 50), max: Math.max(0, ...frames.map((f) => f.bytes)) },
    stageMsP50: { pass: stage('pass'), paint: stage('paint'), readback: stage('readback'), diff: stage('diff'), encode: stage('encode') },
    drag: marks.dragFrom ? { frames: drag.length, fps: span ? drag.length / span : null, latencyMs: { p50: pct(latency, 50), p95: pct(latency, 95) } } : undefined,
    orbit: marks.orbit,
    edit: marks.edit,
    idleFrames: marks.idleFrames,
    notes,
  }
}

const server = net.createServer((s) => {
  server.close()
  sock = s
  s.setNoDelay(true)
  s.on('data', reader(onMessage))
  s.on('error', (e) => notes.push(`leg A: ${e}`))
})
server.listen(0, '127.0.0.1', () => {
  const args = ['--stream', `127.0.0.1:${server.address().port}`, '--size', opt.size, '--dpr', opt.dpr, '--adapter', opt.adapter]
  child = spawn(opt.bin, args, {
    env: { ...process.env, SOLIDCRAFT_RENDER_TOKEN: renderToken, SOLIDCRAFT_CONTROL_TOKEN: controlToken },
    stdio: ['ignore', 'inherit', 'inherit'],
    windowsHide: true,
  })
  child.on('exit', (code) => {
    console.log(JSON.stringify(summary(code), null, 2))
    process.exit(code === 0 ? 0 : 1)
  })
})
setTimeout(() => {
  if (!marks.hello) notes.push('no hello in 15 s')
}, 15_000).unref()
