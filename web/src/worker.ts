// Runs a connection off the page's own thread: everything but drawing and playing.

import { loadExact } from './exact.ts'
import { Link } from './link.ts'
import { Order } from './order.ts'
import type { Paint } from './painter.ts'
import { Close, decodePicture, PROTOCOL_VERSION, type Accepts, type ClientMessage, type CursorImage, type RemoteFile, type Settings } from './protocol.ts'
import { Screen } from './screen.ts'
import { SoundJoiner, type Piece } from './sound.ts'
import { Transfers, type Destination, type LocalFile, type Transfer } from './transfers.ts'

export type ToWorker =
  | { type: 'start'; url: string; settings: Settings; takes: { images: boolean; files: boolean } }
  /** The picture was drawn. */
  | { type: 'shown'; seq: number }
  | { type: 'send'; message: ClientMessage }
  /** `id` is a number above 0 that wasn't used yet. */
  | { type: 'sendImage'; id: number; png: Blob }
  | { type: 'sendFiles'; id: number; files: LocalFile[]; to: Destination }
  /** Fetches files that were offered. */
  | { type: 'download'; id: number }
  | { type: 'cancel'; id: number }
  | { type: 'stop' }

export type FromWorker =
  | { type: 'connected'; host: string; desktop: string }
  /** What happened in the last second. */
  | { type: 'stats'; stats: Stats }
  | { type: 'paint'; paint: Paint }
  | { type: 'sound'; piece: Piece }
  /** null hides the cursor. */
  | { type: 'cursor'; image: CursorImage | null }
  /** Text copied on the desktop. */
  | { type: 'clipboard'; text: string }
  | { type: 'accepts'; accepts: Accepts }
  | { type: 'image'; png: Blob }
  | { type: 'offered'; id: number; files: RemoteFile[]; total: number }
  | { type: 'withdrawn'; id: number }
  | { type: 'received'; id: number; name: string; content: Blob }
  | { type: 'transfer'; transfer: Transfer }
  | { type: 'transferEnded'; transfer: Transfer; error: string | undefined }
  /**
   * The last message. `code` is one of Close's, or undefined if the connection just ended. `lost` says that it was
   * the other end or the network, so another try may work.
   */
  | { type: 'closed'; code: number | undefined; reason: string; lost: boolean }

export interface Stats {
  /** Pictures drawn that show something new. */
  pictures: number
  /** Bytes of pictures received. */
  bytes: number
  /** Milliseconds from having such a picture's data to having drawn it, on average. */
  delay: number | undefined
}

const scope = self as unknown as {
  postMessage(m: FromWorker, transfer?: Transferable[]): void
  onmessage: ((e: MessageEvent<ToWorker>) => void) | null
}

let link: Link | undefined
let screen: Screen | undefined
let transfers: Transfers | undefined
let over = false

/** When pictures that show something new and aren't drawn yet arrived, by their number. */
const arrived = new Map<number, number>()
let bytes = 0
let delays: number[] = []

function drawn(seq: number) {
  const at = arrived.get(seq)
  if (at !== undefined) delays.push(performance.now() - at)
  // Pictures are drawn in order: the ones before it were left out.
  for (const s of arrived.keys()) if (s <= seq) arrived.delete(s)
}

function reportStats() {
  const delay = delays.length ? delays.reduce((a, b) => a + b) / delays.length : undefined
  scope.postMessage({ type: 'stats', stats: { pictures: delays.length, bytes, delay } })
  bytes = 0
  delays = []
}
let reporting: ReturnType<typeof setInterval> | undefined

function end(code: number | undefined, reason: string, lost = false) {
  if (over) return
  over = true
  clearInterval(reporting)
  link?.close()
  screen?.close()
  scope.postMessage({ type: 'closed', code, reason, lost })
}

async function start({ url, settings, takes }: Extract<ToWorker, { type: 'start' }>) {
  await loadExact()
  if (over) return
  const order = new Order()
  const sounds = new SoundJoiner()
  const requestKeyframe = () => link?.send({ type: 'requestKeyframe' })
  screen = new Screen({
    paint(paint) {
      const parts: Transferable[] = paint.pixels.map((p) => p.rgba.buffer)
      if (paint.frame) parts.push(paint.frame)
      if (paint.image) parts.push(paint.image)
      scope.postMessage({ type: 'paint', paint }, parts)
    },
    skipped: (seq) => link?.send({ type: 'ack', seq }),
    lost: requestKeyframe,
    failed: (message) => end(Close.error, message),
  })
  const show = screen
  const files = new Transfers(() => link!.streams.start(), (s) => link!.streams.done(s), {
    progress: (transfer) => scope.postMessage({ type: 'transfer', transfer }),
    ended: (transfer, error) => scope.postMessage({ type: 'transferEnded', transfer, error }),
    image: (png) => scope.postMessage({ type: 'image', png }),
    offered: (id, files, total) => scope.postMessage({ type: 'offered', id, files, total }),
    withdrawn: (id) => scope.postMessage({ type: 'withdrawn', id }),
    received: (id, name, content) => scope.postMessage({ type: 'received', id, name, content }),
  })
  transfers = files
  let carries = false
  link = new Link(url, {
    version(protocol, streams) {
      carries = streams
      if (protocol !== PROTOCOL_VERSION) {
        end(Close.version, `This page speaks Slipstream protocol ${PROTOCOL_VERSION}, but the server ${protocol}. Reload the page.`)
      }
    },
    message(m) {
      if (m.type === 'cursor' || m.type === 'clipboard') scope.postMessage(m)
      if (m.type === 'accepts' && carries) {
        files.accepts = m.accepts
        link?.send({ type: 'offer', ...takes })
        scope.postMessage(m)
      }
      if (m.type !== 'welcome') return
      link?.send({ type: 'settings', settings })
      scope.postMessage({ type: 'connected', host: m.host, desktop: m.desktop })
      reporting ??= setInterval(reportStats, 1000)
    },
    picture(stream) {
      if (over) return
      try {
        const picture = decodePicture(stream)
        // Others only sharpen what is there already.
        if (picture.video.length || picture.still.length || picture.moves.length) arrived.set(picture.seq, performance.now())
        bytes += stream.length
        for (const p of order.add(picture)) show.show(p)
      } catch (e) {
        end(Close.error, e instanceof Error ? e.message : String(e))
      }
    },
    sound(packet) {
      for (const piece of sounds.add(packet)) scope.postMessage({ type: 'sound', piece }, [piece.left.buffer, piece.right.buffer])
    },
    pictureLost() {
      order.skip()
      requestKeyframe()
    },
    stream: (s) => void files.receive(s),
    closed: (code, reason) => end(code, reason, true),
  })
}

scope.onmessage = ({ data }) => {
  switch (data.type) {
    case 'start':
      start(data).catch((e) => end(Close.error, e instanceof Error ? e.message : String(e)))
      break
    case 'shown':
      // This sets the pace: the host only has a few pictures on the way.
      link?.send({ type: 'ack', seq: data.seq })
      drawn(data.seq)
      break
    case 'send':
      link?.send(data.message)
      break
    case 'sendImage':
      void transfers?.sendImage(data.id, data.png)
      break
    case 'sendFiles':
      void transfers?.sendFiles(data.id, data.files, data.to)
      break
    case 'download':
      void transfers?.download(data.id)
      break
    case 'cancel':
      transfers?.cancel(data.id)
      break
    case 'stop':
      end(Close.done, '')
      break
  }
}
