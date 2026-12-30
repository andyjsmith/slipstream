// The vectors are encoded by crates/proto, see its tests/vectors.rs.

import assert from 'node:assert/strict'
import { readFileSync, writeFileSync } from 'node:fs'
import { test } from 'node:test'
import { loadExact, unpackExact } from '../src/exact.ts'
import { straightRgba } from '../src/cursor.ts'
import { linuxKey } from '../src/keys.ts'
import { SoundJoiner } from '../src/sound.ts'
import { Order } from '../src/order.ts'
import { answer, decode, decodeAnswer, decodeOpening, decodePicture, encode, encodeOpening, joinRows, stillPlaces, unpackBlocks, type ClientMessage, type Picture } from '../src/protocol.ts'
import { codecOf } from '../src/screen.ts'
import { SOFTWARE } from '../src/painter_gl.ts'
import { plain } from '../src/pick.ts'
import { Pace, Streams, type Stream } from '../src/streams.ts'
import { safeName, Transfers, type TransferEvents } from '../src/transfers.ts'
import { crc32 } from '../src/zip.ts'

const vectors: Record<string, string> = JSON.parse(
  readFileSync('../bridge/testdata/vectors.json', 'utf8'),
)
const bytes = (name: string) => new Uint8Array(Buffer.from(vectors[name]!, 'hex'))
const body = (name: string) => bytes(name).subarray(4)

test('client messages match Slipstream', () => {
  const messages: Record<string, ClientMessage> = {
    mouseMove: { type: 'mouseMove', x: 65535, y: 300 },
    mouseButton: { type: 'mouseButton', button: 'forward', pressed: true },
    wheel: { type: 'wheel', dx: -120, dy: 240 },
    key: { type: 'key', code: linuxKey('MetaLeft')!, pressed: true },
    key2: { type: 'key', code: linuxKey('F24')!, pressed: false },
    releaseAll: { type: 'releaseAll' },
    offer: { type: 'offer', images: true, files: false },
    ack: { type: 'ack', seq: 5_000_000_000 },
    requestKeyframe: { type: 'requestKeyframe' },
    clientClipboard: { type: 'clipboard', text: 'héllo' },
    screens: { type: 'resize', width: 1920, height: 1080 },
    settings: { type: 'settings', settings: { fps: 144, quality: 80, bitrateMbps: 300, exact: true, audio: false, mode: 'speed', size: 'host' } },
  }
  for (const [name, m] of Object.entries(messages)) assert.deepEqual(encode(m), bytes(name), name)
  assert.deepEqual(encode({ type: 'releaseAll' }, [1]), Uint8Array.of(1, 1, 0, 0, 0, 4))
})

test('server messages match Slipstream', () => {
  assert.deepEqual(decode(body('welcome')), { type: 'welcome', maxFps: 240, host: 'violet', desktop: 'Virtual machine é' })
  assert.deepEqual(decode(body('cursor')), {
    type: 'cursor',
    image: { width: 1, height: 2, hotX: 0, hotY: 1, bgra: Uint8Array.of(1, 2, 3, 4, 5, 6, 7, 8) },
  })
  assert.deepEqual(decode(body('cursorNone')), { type: 'cursor', image: null })
  assert.deepEqual(decode(body('clipboard')), { type: 'clipboard', text: 'héllo' })
  assert.deepEqual(decode(body('wait')), { type: 'other' })
  assert.deepEqual(decode(body('accepts')), { type: 'accepts', accepts: { images: true, files: false, drops: true } })
  assert.throws(() => decode(body('clipboard').subarray(0, 4)))
})

test('pictures and exact pixels match Slipstream', async () => {
  await loadExact()
  const p = decodePicture(new Uint8Array([...bytes('pictureHeader'), ...bytes('exact')]))
  assert.deepEqual([p.seq, p.keyframe, p.width, p.height, p.video.length], [300, false, 100, 40, 0])
  assert.deepEqual(p.changed, [
    { x: 0, y: 0, w: 32, h: 16 }, { x: 96, y: 0, w: 4, h: 16 }, { x: 0, y: 16, w: 32, h: 16 }, { x: 96, y: 32, w: 4, h: 8 },
  ].reduce<Picture['changed']>((all, r) => (r.x === 0 && r.y === 16 ? (all[0]!.h = 32, all) : [...all, r]), []))

  assert.deepEqual(p.moves, [{ x: 16, y: 0, w: 48, h: 32, fromX: 10, fromY: 8 }])

  assert.deepEqual(p.stills, [{ x: 32, y: 0, w: 32, h: 16, fromX: 0, fromY: 0 }])

  const want = bytes('exactPixels')
  const got = unpackExact(p.tiles, p.exact).flatMap(({ rgba }) => [...rgba])
  assert.equal(got.length, want.length)
  for (let i = 0; i < want.length; i += 4) {
    assert.deepEqual(got.slice(i, i + 4), [want[i + 2], want[i + 1], want[i], 255], `pixel ${i / 4}`)
  }
})

test('damaged pictures are errors', () => {
  assert.throws(() => decodePicture(bytes('pictureHeader').subarray(0, 20)))
  for (const bad of [[0, 0xff], [0, 22], Array(9).fill(0xff)]) {
    assert.throws(() => unpackBlocks(Uint8Array.from(bad), 100, 40))
  }
})

test('blocks of a still image follow each other', () => {
  assert.deepEqual(stillPlaces([{ x: 0, y: 0, w: 960, h: 16 }, { x: 1600, y: 1072, w: 88, h: 8 }]), [
    { x: 0, y: 0, w: 960, h: 16, fromX: 0, fromY: 0 },
    { x: 1600, y: 1072, w: 64, h: 8, fromX: 960, fromY: 0 },
    { x: 1664, y: 1072, w: 24, h: 8, fromX: 0, fromY: 16 },
  ])
})

test('tiles below each other become one, and only those', async () => {
  const strip = (x: number, y: number, w: number) => ({ x, y, w, h: 16 })
  assert.deepEqual(joinRows([strip(0, 0, 32), strip(64, 0, 16), strip(0, 16, 32), strip(64, 32, 16)]), [
    { x: 0, y: 0, w: 32, h: 32 }, strip(64, 0, 16), strip(64, 32, 16),
  ])
})

test('pictures are shown in order, from a keyframe on', () => {
  const p = (seq: number, keyframe = false) => ({ seq, keyframe }) as Picture
  const seqs = (all: Picture[]) => all.map((x) => x.seq)
  const o = new Order()
  assert.deepEqual(seqs(o.add(p(1))), [])
  assert.deepEqual(seqs(o.add(p(0, true))), [0, 1])
  assert.deepEqual(seqs(o.add(p(3))), [])
  assert.deepEqual(seqs(o.add(p(4))), [])
  assert.deepEqual(seqs(o.add(p(2))), [2, 3, 4])
  assert.deepEqual(seqs(o.add(p(2))), [], 'one that was shown before')
  // 5 is lost, so 6 is of no use without a keyframe.
  o.skip()
  assert.deepEqual(seqs(o.add(p(6))), [])
  assert.deepEqual(seqs(o.add(p(7, true))), [7])
  assert.deepEqual(seqs(o.add(p(8))), [8])
})

test('the codec comes from the parameter set', () => {
  assert.equal(codecOf(Uint8Array.of(0, 0, 0, 1, 9, 16, 0, 0, 0, 1, 0x67, 0x64, 0, 0x28, 1, 2)), 'avc1.640028')
  assert.throws(() => codecOf(Uint8Array.of(0, 0, 1, 0x65, 1, 2, 3, 4)))
})

test('keys have their Linux codes', () => {
  const codes = { KeyA: 30, KeyM: 50, KeyP: 25, Digit0: 11, F1: 59, F10: 68, F12: 88, F13: 183, ArrowUp: 103, Delete: 111 }
  for (const [code, want] of Object.entries(codes)) assert.equal(linuxKey(code), want, code)
  assert.equal(linuxKey('Fn'), undefined)
})

test('sound is put together, with silence for what is lost', () => {
  const packet = (n: number, value: number) => {
    const b = new DataView(new ArrayBuffer(964))
    b.setUint32(0, n, true)
    for (let i = 0; i < 240; i++) {
      b.setInt16(4 + i * 4, value, true)
      b.setInt16(6 + i * 4, -value, true)
    }
    return new Uint8Array(b.buffer)
  }
  const joiner = new SoundJoiner()
  // The counter runs over; the third is lost, and comes too late.
  assert.deepEqual(joiner.add(packet(0xfffffffe, 16384)), [])
  assert.deepEqual(joiner.add(packet(0xffffffff, 16384)), [])
  const [piece, ...more] = joiner.add(packet(1, 8192))
  assert.equal(more.length, 0)
  assert.deepEqual([0, 479, 480, 719, 720, 959].map((i) => piece!.left[i]), [0.5, 0.5, 0, 0, 0.25, 0.25])
  assert.equal(piece!.right[0], -0.5)
  assert.deepEqual(joiner.add(packet(0, 1)), [])
  assert.deepEqual(joiner.add(new Uint8Array(3)), [])
  // After a long pause it goes on without a long silence.
  assert.equal([1000, 1001, 1002, 1003].flatMap((n) => joiner.add(packet(n, 1))).length, 1)
})

test('cursors lose their premultiplied alpha', () => {
  assert.deepEqual([...straightRgba(Uint8Array.of(0, 64, 128, 128, 9, 9, 9, 0, 1, 2, 3, 255))], [255, 128, 0, 128, 0, 0, 0, 0, 3, 2, 1, 255])
})

test('software drawing is told from graphics cards', () => {
  for (const name of [
    'ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device (Subzero) (0x0000C0DE)), SwiftShader driver)', 'llvmpipe (LLVM 21.1, 256 bits)',
    'ANGLE (Microsoft, Microsoft Basic Render Driver Direct3D11 vs_5_0 ps_5_0)', 'Apple Software Renderer',
  ]) assert.match(name, SOFTWARE)
  for (const name of [
    'ANGLE (NVIDIA, NVIDIA GeForce GTX 980 Direct3D11 vs_5_0 ps_5_0), or similar', 'Apple M2', 'ANGLE (Intel, Mesa Intel(R) UHD Graphics 620, OpenGL ES 3.2)', 'AMD Radeon RX 6600 (radeonsi)',
  ]) assert.doesNotMatch(name, SOFTWARE)
})

test('openings of streams and answers match Slipstream', () => {
  const files = { type: 'files' as const, dropped: true, list: [{ path: ['Fotos é'], size: undefined }, { path: ['Fotos é', 'a.png'], size: 5_000_000_000 }] }
  assert.deepEqual(encodeOpening(files), bytes('openFiles'))
  assert.deepEqual(decodeOpening(body('openFiles')), files)
  assert.deepEqual(encodeOpening({ type: 'image' }), bytes('openImage'))
  assert.deepEqual(decodeOpening(body('openImage')), { type: 'image' })
  assert.deepEqual(answer(), bytes('answerGood'))
  assert.deepEqual(answer('the disk is full'), bytes('answerBad'))
  assert.deepEqual([decodeAnswer(body('answerGood')), decodeAnswer(body('answerBad'))], [undefined, 'the disk is full'])
})

/** A browser's end and a host's, connected as the bridge does it. */
function connected(host: (s: Stream) => void) {
  const log: unknown[] = []
  const received: { name: string; content: Blob }[] = []
  const pass = (to: () => Streams) => (m: Uint8Array) => queueMicrotask(() => to().receive(m))
  const ends: { browser: Streams; host: Streams } = {
    browser: new Streams(pass(() => ends.host), (s) => void transfers.receive(s)),
    host: new Streams(pass(() => ends.browser), host),
  }
  const events: TransferEvents = {
    progress() {},
    ended: (t, error) => log.push([t.name, t.sending, t.done, error]),
    image: (png) => log.push(['image', png.size]),
    offered: (id, files) => log.push(['offered', id, files.length]),
    withdrawn: (id) => log.push(['withdrawn', id]),
    received: (_, name, content) => received.push({ name, content }),
  }
  const transfers: Transfers = new Transfers(() => ends.browser.start(), (s) => ends.browser.done(s), events)
  transfers.accepts = { images: true, files: true, drops: true }
  return { transfers, log, received, host: ends.host }
}

const bytesOf = (n: number) => Uint8Array.from({ length: n }, (_, i) => (i * i) >> 3)

test('files arrive whole at the host', async () => {
  const big = bytesOf(3_000_001)
  let got: Uint8Array | undefined
  const { transfers, log } = connected(async (s) => {
    const what = decodeOpening(await s.readMessage())
    assert.deepEqual(what, { type: 'files', dropped: true, list: [{ path: ['d'], size: undefined }, { path: ['d', 'big'], size: big.length }] })
    got = await s.readExactly(big.length)
    assert.equal(await s.read(), undefined)
    s.end(answer())
  })
  await transfers.sendFiles(1, [{ path: ['d'], content: undefined }, { path: ['d', 'big'], content: new File([big], 'big') }], 'downloads')
  assert.deepEqual(got, big)
  assert.deepEqual(log, [['d', true, big.length, undefined]])
})

test('a host that refuses files in the middle is heard', async () => {
  const { transfers, log } = connected(async (s) => {
    await s.readMessage()
    s.end(answer('the disk is full'))
  })
  await transfers.sendFiles(1, [{ path: ['big'], content: new File([bytesOf(5_000_000)], 'big') }], 'downloads')
  assert.deepEqual([(log[0] as unknown[])[0], (log[0] as unknown[])[3]], ['big', 'the disk is full'])
})

test('transfers can be canceled, also before their turn', async () => {
  const { transfers, log } = connected(() => {}) // reads nothing
  const file = [{ path: ['a'], content: new File([bytesOf(5_000_000)], 'a') }]
  const both = [transfers.sendFiles(1, file, 'downloads'), transfers.sendFiles(2, [{ path: ['b'], content: undefined }], 'downloads')]
  await new Promise((r) => setTimeout(r, 20))
  transfers.cancel(2)
  transfers.cancel(1)
  await Promise.all(both)
  assert.deepEqual(log.map((l) => [(l as unknown[])[0], (l as unknown[])[3]]), [['a', undefined], ['b', undefined]])
})

test('copied files wait for the user, and come as an archive', async () => {
  const { transfers, log, received, host } = connected(() => {})
  const content = bytesOf(700_000)
  const offer = async () => {
    const s = host.start()
    await s.write(encodeOpening({ type: 'files', dropped: false, list: [{ path: ['d'], size: undefined }, { path: ['d', 'ü.txt'], size: content.length }] }))
    s.write(content).then(() => s.end(), () => {})
    return s
  }
  const settle = () => new Promise((r) => setTimeout(r, 20))
  await offer()
  await settle()
  const second = await offer()
  await settle()
  // The newer files replace the others.
  assert.deepEqual(log, [['offered', -1, 2], ['withdrawn', -1], ['offered', -2, 2]])
  await transfers.download(-2)
  assert.equal(decodeAnswer(await second.readMessage()), undefined)
  assert.equal(received[0]!.name, 'd.zip')
  writeFileSync('node_modules/.tmp/d.zip', new Uint8Array(await received[0]!.content.arrayBuffer()))
  writeFileSync('node_modules/.tmp/content', content)
})

test('names cannot lead out of an archive', () => {
  assert.deepEqual(['../a', 'a\\b', 'C:x', '.x'].map(safeName), ['.._a', 'a_b', 'C_x', '.x'])
  for (const bad of ['', '.', '..']) assert.throws(() => safeName(bad))
  assert.equal(crc32(new TextEncoder().encode('123456789')), 0xcbf43926)
})

test('folders from an input element come before their files', () => {
  const file = (path: string) => Object.assign(new File(['x'], path.split('/').pop()!), {}) && Object.defineProperty(new File(['x'], path.split('/').pop()!), 'webkitRelativePath', { value: path })
  assert.deepEqual(plain([file('a/b/c'), file('a/d')]).map((f) => [f.path.join('/'), !!f.content]), [['a', false], ['a/b', false], ['a/b/c', true], ['a/d', true]])
})

test('the pace drops when parts have to wait', () => {
  const run = (delay: (onWay: number) => number) => {
    const p = new Pace()
    const way: { size: number; until: number }[] = []
    let [now, onWay, most] = [0, 0, 0]
    for (let i = 0; i < 20_000; i++, now++) {
      while (p.open) {
        p.sent(65536, now)
        onWay += 65536
        way.push({ size: 65536, until: now + delay(onWay) })
      }
      if (i > 10_000) most = Math.max(most, onWay)
      while (way.length && way[0]!.until <= now) {
        const { size } = way.shift()!
        onWay -= size
        p.taken(size, now)
      }
    }
    return most
  }
  // 1 ms away without a limit, and 10 ms away with 1 MB per second.
  assert.ok(run(() => 1) >= 2 << 20)
  assert.ok(run((onWay) => 10 + onWay / 1000) <= 256 << 10)
})
