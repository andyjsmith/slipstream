// postcard's format: integers as LEB128 varints (signed ones zigzag-encoded),
// texts and lists with their length in front, enums as the variant's number.

const decoder = new TextDecoder()
const encoder = new TextEncoder()

export class Reader {
  private at = 0
  private bytes: Uint8Array

  constructor(bytes: Uint8Array) {
    this.bytes = bytes
  }

  u8(): number {
    const b = this.bytes[this.at++]
    if (b === undefined) throw new Error('Message is cut short')
    return b
  }

  bool(): boolean {
    return this.u8() !== 0
  }

  /** An unsigned number of any size, exact up to 2^53. */
  uint(): number {
    let value = 0
    for (let scale = 1; scale < 2 ** 64; scale *= 128) {
      const b = this.u8()
      value += (b & 0x7f) * scale
      if (b < 0x80) return value
    }
    throw new Error('Message has a bad number')
  }

  /** The next `length` bytes, without copying them. */
  take(length: number): Uint8Array {
    if (length > this.bytes.length - this.at) throw new Error('Message is cut short')
    return this.bytes.subarray(this.at, (this.at += length))
  }

  blob(): Uint8Array {
    return this.take(this.uint())
  }

  text(): string {
    return decoder.decode(this.blob())
  }
}

export class Writer {
  private out: number[] = []

  uint(value: number): this {
    while (value >= 128) {
      this.out.push((value % 128) | 0x80)
      value = Math.floor(value / 128)
    }
    this.out.push(value)
    return this
  }

  /** A signed 32-bit number. */
  int(value: number): this {
    return this.uint(((value << 1) ^ (value >> 31)) >>> 0)
  }

  u8(value: number): this {
    this.out.push(value & 0xff)
    return this
  }

  bool(value: boolean): this {
    return this.u8(value ? 1 : 0)
  }

  text(value: string): this {
    const bytes = encoder.encode(value)
    this.uint(bytes.length)
    for (const b of bytes) this.out.push(b)
    return this
  }

  /** The message with its length in front, after `prefix`. */
  finish(prefix: number[] = []): Uint8Array<ArrayBuffer> {
    const n = this.out.length
    const all = new Uint8Array(prefix.length + 4 + n)
    all.set(prefix)
    new DataView(all.buffer).setUint32(prefix.length, n, true)
    all.set(this.out, prefix.length + 4)
    return all
  }
}
