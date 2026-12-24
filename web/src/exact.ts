import { ZSTDDecoder } from 'zstddec'
import type { Rect } from './protocol.ts'

/** Pixels ready to be put on a canvas. */
export interface Pixels extends Rect {
  rgba: Uint8ClampedArray<ArrayBuffer>
}

const zstd = new ZSTDDecoder()

/** Has to finish before the first call to unpackExact. */
export const loadExact = (): Promise<void> => zstd.init()

/**
 * Unpacks exact pixels: BGRA for one tile after the other, each pixel as the
 * difference from its left neighbor, all of it compressed with zstd. Tiles
 * right below each other are returned as one.
 */
export function unpackExact(tiles: Rect[], packed: Uint8Array): Pixels[] {
  const size = tiles.reduce((sum, t) => sum + t.w * t.h * 4, 0)
  if (!size) return []
  const data = zstd.decode(packed, size)
  if (data.length !== size) throw new Error('Exact pixels have the wrong size')

  const out: Pixels[] = []
  let at = 0
  for (let i = 0; i < tiles.length; ) {
    const area = { ...tiles[i++]! }
    for (let t = tiles[i]; t && t.x === area.x && t.w === area.w && t.y === area.y + area.h; t = tiles[++i]) {
      area.h += t.h
    }
    const rgba = new Uint8ClampedArray(area.w * area.h * 4)
    const row = area.w * 4
    for (let o = 0; o < rgba.length; ) {
      let [b, g, r] = [0, 0, 0]
      for (const end = o + row; o < end; o += 4, at += 4) {
        rgba[o] = r = (r + data[at + 2]!) & 0xff
        rgba[o + 1] = g = (g + data[at + 1]!) & 0xff
        rgba[o + 2] = b = (b + data[at]!) & 0xff
        rgba[o + 3] = 255
      }
    }
    out.push({ ...area, rgba })
  }
  return out
}
