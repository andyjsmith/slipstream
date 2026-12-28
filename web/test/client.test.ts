// The vectors are encoded by crates/proto, see its tests/vectors.rs.

import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { loadExact, unpackExact } from '../src/exact.ts'
import { straightRgba } from '../src/cursor.ts'
import { linuxKey } from '../src/keys.ts'
import { SoundJoiner } from '../src/sound.ts'
import { Order } from '../src/order.ts'
import { decode, decodePicture, encode, joinRows, stillPlaces, unpackBlocks, type ClientMessage, type Picture } from '../src/protocol.ts'
import { codecOf } from '../src/screen.ts'
import { SOFTWARE } from '../src/painter_gl.ts'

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
    ack: { type: 'ack', seq: 5_000_000_000 },
    requestKeyframe: { type: 'requestKeyframe' },
    clientClipboard: { type: 'clipboard', text: 'héllo' },
    screens: { type: 'resize', width: 1920, height: 1080 },
    settings: { type: 'settings', settings: { fps: 144, quality: 80, bitrateMbps: 300, exact: true, audio: false, mode: 'speed' } },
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
