import type { CursorImage } from './protocol.ts'

/** The largest cursor browsers show. */
const MAX_SIZE = 128

/** Turns premultiplied BGRA into the RGBA that canvases take. */
export function straightRgba(bgra: Uint8Array): Uint8ClampedArray<ArrayBuffer> {
  const out = new Uint8ClampedArray(bgra.length)
  for (let i = 0; i + 3 < bgra.length; i += 4) {
    const alpha = bgra[i + 3]!
    if (!alpha) continue
    out[i] = (bgra[i + 2]! * 255) / alpha
    out[i + 1] = (bgra[i + 1]! * 255) / alpha
    out[i + 2] = (bgra[i]! * 255) / alpha
    out[i + 3] = alpha
  }
  return out
}

/** The CSS for a cursor that looks like the desktop's; null hides it. */
export function cursorStyle(image: CursorImage | null): string {
  if (!image) return 'none'
  const { width, height, hotX, hotY, bgra } = image
  if (!width || !height || width > MAX_SIZE || height > MAX_SIZE || bgra.length !== width * height * 4) return 'default'
  const canvas = document.createElement('canvas')
  canvas.width = width
  canvas.height = height
  canvas.getContext('2d')!.putImageData(new ImageData(straightRgba(bgra), width, height), 0, 0)
  return `url(${canvas.toDataURL()}) ${Math.min(hotX, width - 1)} ${Math.min(hotY, height - 1)}, default`
}
