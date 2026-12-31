// Slipstream's messages. crates/proto defines them; variants are numbered in the order they are declared there.

import { Reader, Writer } from './wire.ts'

/** The protocol version spoken here. The bridge has its own (bridge/wire.go), and both must be the same. */
export const PROTOCOL_VERSION = 12

/** Why a host closes the connection. */
export const Close = { done: 0, refused: 1, replaced: 2, error: 3, stopped: 4, notAllowed: 5, version: 6 } as const

/** What matters most: the highest frame rate, less work for the host, or as few bytes as possible. */
export type Mode = 'speed' | 'lowCpu' | 'lowBandwidth'
const MODES: Mode[] = ['speed', 'lowCpu', 'lowBandwidth']
/**
 * Which size the desktop has: that of the computer's own monitors if it has real ones and else the viewer's, always the
 * viewer's, or always its own.
 */
export type Size = 'auto' | 'viewer' | 'host'
const SIZES: Size[] = ['auto', 'viewer', 'host']

export interface Settings {
  /** Highest frame rate; 0 means as fast as the host allows. */
  fps: number
  /** Sharpness of moving pictures, 1 to 100. */
  quality: number
  /** Megabits per second; 0 lets the host decide. */
  bitrateMbps: number
  /** Resend areas that stopped changing as exact pixels. */
  exact: boolean
  audio: boolean
  mode: Mode
  size: Size
}

export type MouseButton = 'left' | 'right' | 'middle' | 'back' | 'forward'
const BUTTONS: MouseButton[] = ['left', 'right', 'middle', 'back', 'forward']

export type ClientMessage =
  /** Position across the screen, 0 to 65535 on each axis. */
  | { type: 'mouseMove'; x: number; y: number }
  | { type: 'mouseButton'; button: MouseButton; pressed: boolean }
  /** 120 units per notch. Positive is right and down. */
  | { type: 'wheel'; dx: number; dy: number }
  /** A Linux key code. */
  | { type: 'key'; code: number; pressed: boolean }
  | { type: 'releaseAll' }
  | { type: 'ack'; seq: number }
  | { type: 'requestKeyframe' }
  | { type: 'settings'; settings: Settings }
  /** The size the screen should have. The pictures say what came of it. */
  | { type: 'resize'; width: number; height: number }
  /** Text the user copied. */
  | { type: 'clipboard'; text: string }
  /** What the viewer takes from the remote clipboard. */
  | { type: 'offer'; images: boolean; files: boolean }

/** Hosts don't take more text than this for the clipboard, in bytes. */
export const MAX_CLIPBOARD = 1 << 20

/** Virtual machines have only one screen. */
const SCREEN = 0

/** Encodes a message with its length in front, after `prefix`. */
export function encode(m: ClientMessage, prefix: number[] = []): Uint8Array<ArrayBuffer> {
  const w = new Writer()
  switch (m.type) {
    case 'mouseMove':
      w.uint(0).u8(SCREEN).uint(m.x).uint(m.y)
      break
    case 'mouseButton':
      w.uint(1).uint(BUTTONS.indexOf(m.button)).bool(m.pressed)
      break
    case 'wheel':
      w.uint(2).int(m.dx).int(m.dy)
      break
    case 'key':
      w.uint(3).uint(m.code).bool(m.pressed)
      break
    case 'releaseAll':
      w.uint(4)
      break
    case 'ack':
      w.uint(5).u8(SCREEN).uint(m.seq)
      break
    case 'requestKeyframe':
      w.uint(6).u8(SCREEN)
      break
    case 'resize':
      // A list of one screen at 0, 0. A scale of 0 leaves that to the desktop.
      w.uint(8).uint(1).int(0).int(0).uint(m.width).uint(m.height).uint(0)
      break
    case 'clipboard':
      w.uint(9).text(m.text)
      break
    case 'offer':
      // No microphone, no printer, and no camera.
      w.uint(11).bool(false).bool(false).bool(m.images).bool(m.files).uint(0)
      break
    case 'settings': {
      const s = m.settings
      w.uint(7).uint(s.fps).u8(s.quality).uint(s.bitrateMbps).bool(s.exact).bool(s.audio).uint(MODES.indexOf(s.mode)).uint(SIZES.indexOf(s.size))
      break
    }
  }
  return w.finish(prefix)
}

export interface CursorImage {
  width: number
  height: number
  hotX: number
  hotY: number
  /** Premultiplied BGRA. */
  bgra: Uint8Array
}

/** What a host takes. */
export interface Accepts {
  /** Images on the clipboard. */
  images: boolean
  /** Files on the clipboard. */
  files: boolean
  /** Files for the downloads of the remote user. */
  drops: boolean
}

export type ServerMessage =
  | { type: 'welcome'; maxFps: number; host: string; desktop: string }
  /** null hides the cursor. */
  | { type: 'cursor'; image: CursorImage | null }
  | { type: 'clipboard'; text: string }
  | { type: 'accepts'; accepts: Accepts }
  /** One that only matters while logging in, which the server does. */
  | { type: 'other' }

/** Decodes a message, given without its length. */
export function decode(bytes: Uint8Array): ServerMessage {
  const r = new Reader(bytes)
  switch (r.uint()) {
    case 0: {
      const maxFps = r.uint()
      r.uint() // the codec: there is only H.264
      r.uint() // how many screens it can have
      return { type: 'welcome', maxFps, host: r.text(), desktop: r.text() }
    }
    case 4: {
      if (!r.bool()) return { type: 'cursor', image: null }
      const [width, height, hotX, hotY] = [r.uint(), r.uint(), r.uint(), r.uint()]
      return { type: 'cursor', image: { width, height, hotX, hotY, bgra: r.blob() } }
    }
    case 5:
      return { type: 'clipboard', text: r.text() }
    case 7:
      r.take(3) // microphone, printer, and USB devices
      return { type: 'accepts', accepts: { images: r.bool(), files: r.bool(), drops: r.bool() } }
    default:
      return { type: 'other' }
  }
}

/** Largest image on the clipboard, as a PNG file. */
export const MAX_IMAGE = 64 << 20
/** Most that copied files may have together. */
export const MAX_COPIED = 512 << 20
/** Most files and folders at once. */
export const MAX_FILES = 20_000

export interface RemoteFile {
  /** Its name, after those of the folders it is in. */
  path: string[]
  /** undefined for folders. */
  size: number | undefined
}

/** The first message on a stream with files or an image. */
export type Opening = { type: 'image' } | { type: 'files'; dropped: boolean; list: RemoteFile[] } | { type: 'other' }

export function encodeOpening(o: Exclude<Opening, { type: 'other' }>): Uint8Array {
  const w = new Writer()
  if (o.type === 'image') return w.uint(2).finish()
  w.uint(3).bool(o.dropped).uint(o.list.length)
  for (const f of o.list) {
    w.uint(f.path.length)
    for (const name of f.path) w.text(name)
    w.bool(f.size !== undefined)
    if (f.size !== undefined) w.uint(f.size)
  }
  return w.finish()
}

export function decodeOpening(bytes: Uint8Array): Opening {
  const r = new Reader(bytes)
  switch (r.uint()) {
    case 2:
      return { type: 'image' }
    case 3: {
      const dropped = r.bool()
      const list = Array.from({ length: Math.min(r.uint(), MAX_FILES + 1) }, () => {
        const path = Array.from({ length: Math.min(r.uint(), 101) }, () => r.text())
        if (!path.length || path.length > 100) throw new Error('Bad name of a file')
        return { path, size: r.bool() ? r.uint() : undefined }
      })
      return { type: 'files', dropped, list }
    }
    default:
      return { type: 'other' }
  }
}

/** Says how a stream went: well, or why not. */
export function answer(error?: string): Uint8Array {
  return error === undefined ? new Writer().uint(0).finish() : new Writer().uint(1).text(error).finish()
}

/** The error in an answer, if there is one. */
export function decodeAnswer(bytes: Uint8Array): string | undefined {
  const r = new Reader(bytes)
  return r.uint() === 0 ? undefined : r.text()
}

export interface Rect {
  x: number
  y: number
  w: number
  h: number
}

/** An area that shows what was at `fromX`, `fromY` before, such as a dragged window. */
export interface Move extends Rect {
  fromX: number
  fromY: number
}

/** A part of the picture, and where it is in the still image. */
export interface StillPart extends Rect {
  fromX: number
  fromY: number
}

export interface Picture {
  seq: number
  keyframe: boolean
  width: number
  height: number
  /** Areas to copy within the picture shown so far, before anything else. */
  moves: Move[]
  /** H.264 as an Annex B byte stream; empty if there are only moves or exact pixels. */
  video: Uint8Array
  /** What the video changed. The rest may show exact pixels, and must stay. */
  changed: Rect[]
  /** A JPEG image with small changes, or empty. */
  still: Uint8Array
  /** Where its parts belong. */
  stills: StillPart[]
  /** Areas with exact pixels, which `exact` holds compressed. */
  tiles: Rect[]
  exact: Uint8Array
}

const MAX_SIZE = 8192

/** Decodes a picture's whole stream. */
export function decodePicture(stream: Uint8Array): Picture {
  if (stream.length < 4) throw new Error('Picture is cut short')
  const head = new DataView(stream.buffer, stream.byteOffset).getUint32(0, true)
  const all = new Reader(stream.subarray(4))
  const r = new Reader(all.take(head))
  r.u8() // the screen
  const seq = r.uint()
  const keyframe = r.bool()
  r.uint() // how long the host took
  const [width, height] = [r.uint(), r.uint()]
  if (width < 16 || height < 16 || width > MAX_SIZE || height > MAX_SIZE) {
    throw new Error(`Unusable picture size ${width}×${height}`)
  }
  const inside = (x: number, y: number, a: Rect) => a.w > 0 && a.h > 0 && x + a.w <= width && y + a.h <= height
  let moved = 0
  const moves = Array.from({ length: r.uint() }, () => {
    const m = { x: r.uint(), y: r.uint(), w: r.uint(), h: r.uint(), fromX: r.uint(), fromY: r.uint() }
    // They never overlap, so more than the whole picture can't be right either.
    moved += m.w * m.h
    if (!inside(m.x, m.y, m) || !inside(m.fromX, m.fromY, m) || moved > width * height) throw new Error('Move outside the picture')
    return m
  })
  const videoLength = r.uint()
  const changed = unpackBlocks(r.blob(), width, height)
  const stillLength = r.uint()
  const stills = stillPlaces(unpackBlocks(r.blob(), width, height))
  const tiles = Array.from({ length: r.uint() }, () => {
    const t = { x: r.uint(), y: r.uint(), w: r.uint(), h: r.uint() }
    if (!inside(t.x, t.y, t)) throw new Error('Exact pixels outside the picture')
    return t
  })
  return {
    seq, keyframe, width, height, moves,
    video: all.take(videoLength),
    changed: joinRows(changed),
    still: all.take(stillLength),
    stills,
    tiles,
    exact: stream.subarray(4 + head + videoLength + stillLength),
  }
}

const BLOCK = 16

/**
 * Unpacks which 16×16 blocks changed: lengths of runs, alternating between
 * unchanged and changed. Returns strips one block high.
 */
export function unpackBlocks(packed: Uint8Array, width: number, height: number): Rect[] {
  const across = Math.ceil(width / BLOCK)
  const total = across * Math.ceil(height / BLOCK)
  const out: Rect[] = []
  let at = 0
  let changed = false
  for (let i = 0; i < packed.length; ) {
    let run = 0
    for (let scale = 1; ; scale *= 128) {
      const b = packed[i++]
      if (b === undefined || scale > 2 ** 28) throw new Error('Damaged block list')
      run += (b & 0x7f) * scale
      if (b < 0x80) break
    }
    const end = at + run
    if (end > total) throw new Error('Block list is longer than the picture')
    while (changed && at < end) {
      const column = at % across
      const length = Math.min(end - at, across - column)
      const [x, y] = [column * BLOCK, Math.floor(at / across) * BLOCK]
      out.push({ x, y, w: Math.min(length * BLOCK, width - x), h: Math.min(BLOCK, height - y) })
      at += length
    }
    at = end
    changed = !changed
  }
  return out
}

/** Blocks side by side in a still image. */
const STILLS_ACROSS = 64

/** Finds each strip of blocks in a still image, which has all blocks one after the other. */
export function stillPlaces(strips: Rect[]): StillPart[] {
  const out: StillPart[] = []
  let n = 0
  for (const s of strips) {
    const end = s.x + s.w
    for (let x = s.x; x < end; ) {
      const length = Math.min(Math.ceil((end - x) / BLOCK), STILLS_ACROSS - (n % STILLS_ACROSS))
      const w = Math.min(length * BLOCK, end - x)
      out.push({ x, y: s.y, w, h: s.h, fromX: (n % STILLS_ACROSS) * BLOCK, fromY: Math.floor(n / STILLS_ACROSS) * BLOCK })
      x += w
      n += length
    }
  }
  return out
}

/** Joins strips that sit exactly below each other, so there is less to draw. */
export function joinRows(strips: Rect[]): Rect[] {
  const out: Rect[] = []
  const open = new Map<string, Rect>()
  for (const s of strips) {
    const key = `${s.x},${s.w}`
    const above = open.get(key)
    if (above && above.y + above.h === s.y) {
      above.h += s.h
      continue
    }
    const r = { ...s }
    out.push(r)
    open.set(key, r)
  }
  return out
}
