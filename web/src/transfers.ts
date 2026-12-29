// Files and images on their way between the browser and the host.

import { answer, decodeAnswer, decodeOpening, encodeOpening, MAX_COPIED, MAX_FILES, MAX_IMAGE, type Accepts, type RemoteFile } from './protocol.ts'
import { Answered, type Stream } from './streams.ts'
import { crc32, zip, type Entry } from './zip.ts'

export interface Transfer {
  id: number
  /** What is transferred, for people to read. */
  name: string
  /** Whether it goes to the remote desktop. */
  sending: boolean
  /** Bytes transferred so far, and all of them. */
  done: number
  total: number
}

/** A file to send. Folders have no content, and come before what is in them. */
export interface LocalFile {
  path: string[]
  content: File | undefined
}

/** Where files go: into the downloads of the remote user, or onto the remote clipboard. */
export type Destination = 'downloads' | 'clipboard'

export interface TransferEvents {
  progress(t: Transfer): void
  ended(t: Transfer, error: string | undefined): void
  image(png: Blob): void
  /** Files were copied on the remote desktop, and can be downloaded. */
  offered(id: number, files: RemoteFile[], total: number): void
  /** They no longer can. */
  withdrawn(id: number): void
  /** Files that were asked for. */
  received(id: number, name: string, content: Blob): void
}

interface Running {
  t: Transfer
  stream: Stream | undefined
  canceled: boolean
}

const PIECE = 1 << 20
/** Browsers can move large blobs out of the memory. */
const BLOB = 8 << 20
const TICK = 100

export class Transfers {
  accepts: Accepts = { images: false, files: false, drops: false }
  private running = new Map<number, Running>()
  /** The last thing copied in each direction. A newer one replaces it. */
  private copying: number | undefined
  private offer: { id: number; files: RemoteFile[]; stream: Stream } | undefined
  /** Dropped files go one after the other. */
  private queue: Promise<void> = Promise.resolve()
  private queued = new Set<number>()
  private next = 1
  private open: () => Stream
  private close: (s: Stream) => void
  private events: TransferEvents

  constructor(open: () => Stream, close: (s: Stream) => void, events: TransferEvents) {
    this.open = open
    this.close = close
    this.events = events
  }

  async sendImage(id: number, png: Blob): Promise<void> {
    this.replaceCopy(id)
    await this.run({ id, name: 'Image', sending: true, done: 0, total: png.size }, async (s, moved) => {
      if (!this.accepts.images) throw new Error('This host does not take images')
      if (png.size > MAX_IMAGE) throw new Error(`The image is larger than ${MAX_IMAGE >> 20} MB`)
      await deliver(s, async () => {
        await s.write(encodeOpening({ type: 'image' }))
        await send(s, png, 'the image', moved)
      })
    })
  }

  async sendFiles(id: number, files: LocalFile[], to: Destination): Promise<void> {
    const dropped = to === 'downloads'
    const total = files.reduce((sum, f) => sum + (f.content?.size ?? 0), 0)
    const start = () => this.run({ id, name: title(files), sending: true, done: 0, total }, async (s, moved) => {
      if (!(dropped ? this.accepts.drops : this.accepts.files)) throw new Error('This host does not take files')
      if (!files.length) throw new Error('There is nothing to send')
      if (files.length > MAX_FILES) throw new Error(`These are more than ${MAX_FILES} files`)
      if (!dropped && total > MAX_COPIED) throw new Error(`These files are larger than ${MAX_COPIED >> 20} MB`)
      const list = files.map((f) => ({ path: f.path, size: f.content?.size }))
      await deliver(s, async () => {
        await s.write(encodeOpening({ type: 'files', dropped, list }))
        for (const f of files) if (f.content) await send(s, f.content, f.path.join('/'), moved)
      })
    })
    if (!dropped) {
      this.replaceCopy(id)
      return start()
    }
    this.queued.add(id)
    this.queue = this.queue.then(() => {
      if (this.queued.delete(id)) return start()
      this.events.ended({ id, name: title(files), sending: true, done: 0, total }, undefined)
    })
    return this.queue
  }

  cancel(id: number): void {
    const r = this.running.get(id)
    if (r) {
      r.canceled = true
      r.stream?.abort()
    }
    this.queued.delete(id)
  }

  /** The host opened a stream. */
  async receive(s: Stream): Promise<void> {
    try {
      const what = decodeOpening(await s.readMessage())
      if (what.type === 'image') await this.receiveImage(s)
      else if (what.type === 'files' && !what.dropped) this.receiveOffer(s, what.list)
      else throw new Error('The browser does not take this')
    } catch (e) {
      this.refuse(s, e)
    }
  }

  /** Fetches the files that were offered. */
  async download(id: number): Promise<void> {
    const o = this.offer
    if (o?.id !== id || this.running.has(id)) return
    const total = totalOf(o.files)
    const name = title(o.files)
    await this.run({ id, name, sending: false, done: 0, total }, async (s, moved) => {
      const entries: Entry[] = []
      const names = new Set<string>()
      for (const f of o.files) {
        const e = await receiveFile(s, f, moved)
        // Two of them can have the same name once it is made safe.
        if (names.has(e.name)) throw new Error(`There are two files with the name ${e.name}`)
        names.add(e.name)
        entries.push(e)
      }
      if (await s.read()) throw new Error('There is more than was announced')
      s.end(answer())
      const only = entries.length === 1 ? entries[0]! : undefined
      if (only?.content) this.events.received(id, only.name, only.content)
      else this.events.received(id, `${archiveName(entries)}.zip`, zip(entries))
    }, o.stream)
    if (this.offer === o) this.offer = undefined
    this.events.withdrawn(id)
  }

  private async receiveImage(s: Stream): Promise<void> {
    const parts: BlobPart[] = []
    let size = 0
    for (let p; (p = await s.read()); ) {
      size += p.length
      if (size > MAX_IMAGE) throw new Error('The image is too large')
      parts.push(p as Uint8Array<ArrayBuffer>)
    }
    const png = new Blob(parts, { type: 'image/png' })
    const start = new Uint8Array(await png.slice(0, 8).arrayBuffer())
    if (String.fromCharCode(...start) !== '\x89PNG\r\n\x1a\n') throw new Error('This is no PNG image')
    s.end(answer())
    this.close(s)
    this.events.image(png)
  }

  private receiveOffer(s: Stream, files: RemoteFile[]): void {
    if (!files.length || files.length > MAX_FILES || totalOf(files) > MAX_COPIED) throw new Error('Bad list of files')
    const before = this.offer
    if (before) {
      const r = this.running.get(before.id)
      if (r) this.cancel(before.id)
      else {
        before.stream.abort()
        this.close(before.stream)
        this.events.withdrawn(before.id)
      }
    }
    // The page numbers what it sends, from 1 on.
    const id = -this.next++
    this.offer = { id, files, stream: s }
    this.events.offered(id, files, totalOf(files))
  }

  private refuse(s: Stream, e: unknown): void {
    s.end(answer(text(e)))
    this.close(s)
  }

  private replaceCopy(id: number): void {
    if (this.copying !== undefined && this.running.has(this.copying)) this.cancel(this.copying)
    this.copying = id
  }

  private async run(t: Transfer, work: (s: Stream, moved: (bytes: number) => void) => Promise<void>, stream?: Stream): Promise<void> {
    const r: Running = { t, stream, canceled: false }
    this.running.set(t.id, r)
    const progress = () => this.events.progress({ ...t })
    progress()
    const ticking = setInterval(progress, TICK)
    let error: string | undefined
    try {
      r.stream ??= this.open()
      await work(r.stream, (bytes) => (t.done += bytes))
    } catch (e) {
      error = r.canceled ? undefined : text(e)
      r.stream?.abort()
    }
    clearInterval(ticking)
    this.running.delete(t.id)
    if (r.stream) this.close(r.stream)
    this.events.ended({ ...t }, error)
  }
}

const text = (e: unknown) => (e instanceof Error ? e.message : String(e))
const totalOf = (files: RemoteFile[]) => files.reduce((sum, f) => sum + (f.size ?? 0), 0)

/** Sends a blob piece by piece. */
async function send(s: Stream, content: Blob, name: string, moved: (bytes: number) => void): Promise<void> {
  for (let at = 0; at < content.size; at += PIECE) {
    let piece: Uint8Array
    try {
      piece = new Uint8Array(await content.slice(at, at + PIECE).arrayBuffer())
    } catch {
      throw new Error(`Cannot read ${name}`)
    }
    if (piece.length !== Math.min(PIECE, content.size - at)) throw new Error(`Cannot read ${name}: it has changed`)
    for (let i = 0; i < piece.length; i += 64 << 10) {
      const part = piece.subarray(i, i + (64 << 10))
      await s.write(part)
      moved(part.length)
    }
  }
}

/** Sends something, and waits until the other side says that it has everything. */
async function deliver(s: Stream, write: () => Promise<void>): Promise<void> {
  try {
    await write()
  } catch (e) {
    // It says why.
    if (!(e instanceof Answered)) throw e
  }
  s.end()
  const error = decodeAnswer(await s.readMessage())
  if (error !== undefined) throw new Error(error)
}

async function receiveFile(s: Stream, f: RemoteFile, moved: (bytes: number) => void): Promise<Entry> {
  const name = f.path.map(safeName).join('/')
  if (f.size === undefined) return { name, content: undefined, crc: 0 }
  const blobs: Blob[] = []
  let parts: BlobPart[] = []
  let [crc, left, held] = [0, f.size, 0]
  while (left > 0) {
    const p = await s.read(left)
    if (!p) throw new Error('The transfer ended early')
    crc = crc32(p, crc)
    parts.push(p as Uint8Array<ArrayBuffer>)
    moved(p.length)
    left -= p.length
    held += p.length
    if (held >= BLOB) {
      blobs.push(new Blob(parts))
      parts = []
      held = 0
    }
  }
  return { name, content: new Blob([...blobs, ...parts]), crc }
}

/** A name that leads nowhere else when the archive is unpacked. */
export function safeName(name: string): string {
  const n = name.replace(/[/\\:\u0000-\u001f\u007f]/g, '_')
  if (!n || n === '.' || n === '..') throw new Error('Bad name of a file')
  return n
}

function archiveName(entries: Entry[]): string {
  const tops = entries.filter((e) => !e.name.includes('/'))
  return tops.length === 1 ? tops[0]!.name : 'Files'
}

/** How to name several files to a person. */
export function title(files: { path: string[] }[]): string {
  const tops = files.filter((f) => f.path.length === 1)
  const first = (tops[0]?.path[0] ?? '').replace(/[\u0000-\u001f\u007f]/g, '').slice(0, 80)
  return tops.length > 1 ? `${first} and ${tops.length - 1} more` : first
}
