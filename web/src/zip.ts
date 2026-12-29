// Puts files into a ZIP archive, without compressing them.

const TABLE = Uint32Array.from({ length: 256 }, (_, n) => {
  for (let i = 0; i < 8; i++) n = n & 1 ? (n >>> 1) ^ 0xedb88320 : n >>> 1
  return n
})

export function crc32(bytes: Uint8Array, before = 0): number {
  let c = ~before
  for (let i = 0; i < bytes.length; i++) c = TABLE[(c ^ bytes[i]!) & 0xff]! ^ (c >>> 8)
  return ~c >>> 0
}

export interface Entry {
  /** With slashes between folders. */
  name: string
  /** undefined for a folder. */
  content: Blob | undefined
  crc: number
}

/** Names are in UTF-8. */
const UTF8 = 0x800

/** Works for less than 4 GB and 65,536 entries. */
export function zip(entries: Entry[], now = new Date()): Blob {
  const time = (now.getHours() << 11) | (now.getMinutes() << 5) | (now.getSeconds() >> 1)
  const date = ((now.getFullYear() - 1980) << 9) | ((now.getMonth() + 1) << 5) | now.getDate()
  const parts: BlobPart[] = []
  const index: BlobPart[] = []
  let at = 0
  let indexSize = 0
  for (const e of entries) {
    const name = new TextEncoder().encode(e.content ? e.name : `${e.name}/`)
    const size = e.content?.size ?? 0
    // What both headers have in common, from the version needed on.
    const about = fields([20, 2], [UTF8, 2], [0, 2], [time, 2], [date, 2], [e.crc, 4], [size, 4], [size, 4], [name.length, 2], [0, 2])
    parts.push(fields([0x04034b50, 4]), about, name)
    if (e.content) parts.push(e.content)
    index.push(fields([0x02014b50, 4], [20, 2]), about, fields([0, 2], [0, 2], [0, 2], [e.content ? 0 : 0x10, 4], [at, 4]), name)
    at += 30 + name.length + size
    indexSize += 46 + name.length
  }
  const end = fields([0x06054b50, 4], [0, 2], [0, 2], [entries.length, 2], [entries.length, 2], [indexSize, 4], [at, 4], [0, 2])
  return new Blob([...parts, ...index, end], { type: 'application/zip' })
}

function fields(...all: [value: number, bytes: number][]): Uint8Array<ArrayBuffer> {
  const out: number[] = []
  for (const [value, bytes] of all) for (let i = 0; i < bytes; i++) out.push((value >>> (8 * i)) & 0xff)
  return Uint8Array.from(out)
}
