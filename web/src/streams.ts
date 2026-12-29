// Streams in both directions, which the bridge carries over the websocket. See bridge/streams.go.

const DATA = 0
const END = 1
const ABORTED = 2
const TAKEN = 3
const OPEN = 4
const HEADER = 6
/** Largest part of a stream in one message. */
const PART = 64 << 10

const MIN_WINDOW = 64 << 10
const MAX_WINDOW = 2 << 20
/** Milliseconds a part may take longer than at best. The mouse waits behind these parts, for they share one connection. */
const QUEUEING = 40

/** The other side ended a stream early. */
export class Aborted extends Error {}
/** The other side has answered before it got everything. */
export class Answered extends Error {}

/** Limits how much is on its way. */
export class Pace {
  private window = 4 * MIN_WINDOW
  private onWay = 0
  private parts: { size: number; at: number }[] = []
  private best = Infinity
  private shrunk = 0

  get open(): boolean {
    return this.onWay < this.window
  }

  sent(size: number, now: number): void {
    this.onWay += size
    this.parts.push({ size, at: now })
  }

  taken(size: number, now: number): void {
    while (size > 0 && this.parts.length) {
      const first = this.parts[0]!
      const n = Math.min(size, first.size)
      size -= n
      first.size -= n
      this.onWay -= n
      if (first.size) return
      this.parts.shift()
      const took = now - first.at
      this.best = Math.min(this.best, took)
      if (took <= this.best + QUEUEING) this.window = Math.min(MAX_WINDOW, this.window + n)
      else if (now - this.shrunk > took) {
        this.window = Math.max(MIN_WINDOW, (this.window * 3) / 4)
        this.shrunk = now
      }
    }
  }
}

/** One stream. What was sent and not read yet holds back the other side. */
export class Stream {
  readonly id: number
  private out: (kind: number, data?: Uint8Array) => void
  private pace = new Pace()
  private waiting: Uint8Array[] = []
  private ended = false
  private failed: Error | undefined
  private wake: (() => void)[] = []

  constructor(id: number, out: (kind: number, data?: Uint8Array) => void) {
    this.id = id
    this.out = out
  }

  /** Sends bytes, and returns once there is room for more. */
  async write(bytes: Uint8Array): Promise<void> {
    for (let at = 0; at < bytes.length; at += PART) {
      while (!this.pace.open && !this.failed && !this.answered) await this.change()
      if (this.failed) throw this.failed
      if (this.answered) throw new Answered('The other side wants no more')
      const part = bytes.subarray(at, at + PART)
      this.pace.sent(part.length, performance.now())
      this.out(DATA, part)
    }
  }

  /** Nothing follows from this side after these bytes. */
  end(last?: Uint8Array): void {
    if (!this.failed) this.out(END, last)
  }

  abort(): void {
    if (this.failed) return
    this.out(ABORTED)
    this.fail(new Aborted('The transfer was ended'))
  }

  /** The next bytes, at most `most`; undefined at the end. */
  async read(most = Infinity): Promise<Uint8Array | undefined> {
    while (!this.waiting.length && !this.ended && !this.failed) await this.change()
    if (this.failed) throw this.failed
    const first = this.waiting[0]
    if (!first) return undefined
    const part = first.subarray(0, most)
    if (part.length === first.length) this.waiting.shift()
    else this.waiting[0] = first.subarray(part.length)
    const taken = new Uint8Array(4)
    new DataView(taken.buffer).setUint32(0, part.length, true)
    this.out(TAKEN, taken)
    return part
  }

  async readExactly(length: number): Promise<Uint8Array> {
    const all = new Uint8Array(length)
    for (let at = 0; at < length; ) {
      const part = await this.read(length - at)
      if (!part) throw new Aborted('The transfer ended early')
      all.set(part, at)
      at += part.length
    }
    return all
  }

  /** One message with its length in front. */
  async readMessage(): Promise<Uint8Array> {
    const length = new DataView((await this.readExactly(4)).buffer).getUint32(0, true)
    if (length > 4 << 20) throw new Error('Oversized message')
    return this.readExactly(length)
  }

  receive(kind: number, data: Uint8Array): void {
    if (kind === TAKEN) this.pace.taken(new DataView(data.buffer, data.byteOffset).getUint32(0, true), performance.now())
    else if (kind === ABORTED) this.failed ??= new Aborted('The transfer was ended')
    else {
      if (data.length) this.waiting.push(data)
      if (kind === END) this.ended = true
    }
    this.changed()
  }

  fail(why: Error): void {
    this.failed ??= why
    this.changed()
  }

  private get answered(): boolean {
    return this.ended || this.waiting.length > 0
  }

  private change(): Promise<void> {
    return new Promise((resolve) => this.wake.push(resolve))
  }

  private changed(): void {
    for (const w of this.wake.splice(0)) w()
  }
}

/** All streams of a connection. */
export class Streams {
  private open = new Map<number, Stream>()
  private next = 1
  private send: (message: Uint8Array<ArrayBuffer>) => void
  private opened: (s: Stream) => void

  /** `send` gets messages for the bridge, after their first byte. `opened` is called for streams from the host. */
  constructor(send: (message: Uint8Array<ArrayBuffer>) => void, opened: (s: Stream) => void) {
    this.send = send
    this.opened = opened
  }

  start(): Stream {
    const s = this.add(this.next)
    this.next += 2
    this.message(s.id, OPEN)
    return s
  }

  /** Forgets a stream that is done with. */
  done(s: Stream): void {
    this.open.delete(s.id)
  }

  receive(message: Uint8Array): void {
    const id = new DataView(message.buffer, message.byteOffset).getUint32(1, true)
    const kind = message[5]!
    if (kind === OPEN) this.opened(this.add(id))
    // Others are over here already.
    else this.open.get(id)?.receive(kind, message.subarray(HEADER))
  }

  close(): void {
    for (const s of this.open.values()) s.fail(new Aborted('The connection was lost'))
    this.open.clear()
  }

  private add(id: number): Stream {
    const s = new Stream(id, (kind, data) => this.message(id, kind, data))
    this.open.set(id, s)
    return s
  }

  private message(id: number, kind: number, data?: Uint8Array): void {
    const m = new Uint8Array(HEADER + (data?.length ?? 0))
    m[0] = 2
    new DataView(m.buffer).setUint32(1, id, true)
    m[5] = kind
    if (data) m.set(data, HEADER)
    this.send(m)
  }
}
