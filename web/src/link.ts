import { decode, encode, type ClientMessage, type ServerMessage } from './protocol.ts'
import { Streams, type Stream } from './streams.ts'

export interface LinkEvents {
  /** The server's protocol version, and whether it carries files and images. Comes first. */
  version(protocol: number, streams: boolean): void
  message(m: ServerMessage): void
  /** The whole stream of one picture. */
  picture(stream: Uint8Array): void
  /** One packet of sound. */
  sound(packet: Uint8Array): void
  /** A picture that will never be complete. */
  pictureLost(): void
  /** The host opened a stream with files or an image. */
  stream(s: Stream): void
  /** `code` is one of Slipstream's Close codes, or undefined if the connection just ended. */
  closed(code: number | undefined, reason: string): void
}

// See bridge/bridge.go.
const ABOUT = 0
const MESSAGE = 1
const PICTURE = 2
const SOUND = 3
const STREAM = 4
const PICTURE_HEADER = 6
const PICTURE_END = 1
const PICTURE_ABORTED = 2
const INPUT = 0
const FEEDBACK = 1
const CLOSE_CODES = 4000

/** A connection to a Slipstream host, whose streams the bridge carries over a websocket. */
export class Link {
  private ws: WebSocket
  private events: LinkEvents
  private pictures = new Map<number, Uint8Array[]>()
  readonly streams: Streams

  constructor(url: string, events: LinkEvents) {
    this.events = events
    this.ws = new WebSocket(url)
    this.ws.binaryType = 'arraybuffer'
    this.ws.onmessage = (e: MessageEvent<ArrayBuffer>) => this.receive(new Uint8Array(e.data))
    this.streams = new Streams((m) => this.ws.readyState === WebSocket.OPEN && this.ws.send(m), (s) => events.stream(s))
    this.ws.onclose = (e) => {
      this.streams.close()
      const ours = e.code >= CLOSE_CODES && e.code < CLOSE_CODES + 900
      this.events.closed(ours ? e.code - CLOSE_CODES : undefined, e.reason)
    }
  }

  send(m: ClientMessage): void {
    if (this.ws.readyState !== WebSocket.OPEN) return
    const feedback = m.type === 'ack' || m.type === 'requestKeyframe' || m.type === 'settings' || m.type === 'resize' || m.type === 'offer'
    this.ws.send(encode(m, [feedback ? FEEDBACK : INPUT]))
  }

  close(): void {
    this.ws.close()
  }

  private receive(data: Uint8Array): void {
    switch (data[0]) {
      case ABOUT: {
        const { protocol, streams } = JSON.parse(new TextDecoder().decode(data.subarray(1)))
        this.events.version(protocol, streams === true)
        break
      }
      case MESSAGE:
        this.events.message(decode(data.subarray(1)))
        break
      case PICTURE:
        this.receivePicture(data)
        break
      case SOUND:
        this.events.sound(data.subarray(1))
        break
      case STREAM:
        this.streams.receive(data)
        break
    }
  }

  private receivePicture(data: Uint8Array): void {
    const stream = new DataView(data.buffer).getUint32(1, true)
    const flags = data[5]!
    const parts = this.pictures.get(stream) ?? []
    parts.push(data.subarray(PICTURE_HEADER))
    if (!flags) {
      this.pictures.set(stream, parts)
      return
    }
    this.pictures.delete(stream)
    if (flags & PICTURE_ABORTED) this.events.pictureLost()
    else if (flags & PICTURE_END) this.events.picture(join(parts))
  }
}

function join(parts: Uint8Array[]): Uint8Array {
  if (parts.length === 1) return parts[0]!
  const all = new Uint8Array(parts.reduce((sum, p) => sum + p.length, 0))
  let at = 0
  for (const p of parts) {
    all.set(p, at)
    at += p.length
  }
  return all
}
