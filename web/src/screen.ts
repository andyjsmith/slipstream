import { unpackExact, type Pixels } from './exact.ts'
import type { Paint } from './painter.ts'
import type { Picture } from './protocol.ts'

/** A picture on its way out. */
interface Pending {
  picture: Picture
  /** What the decoder made of its video. */
  frame?: VideoFrame
  /** Small changes, once decoded. */
  image?: ImageBitmap
  pixels: Pixels[]
}

export interface ScreenEvents {
  /** A picture to draw. Its frame belongs to whoever gets this, who has to close it. */
  paint(p: Paint): void
  /** A picture was left out. It counts as shown, or the host would wait for it. */
  skipped(seq: number): void
  /** Decoding failed. Nothing more is shown until a keyframe comes. */
  lost(): void
  /** The browser can't show this at all. */
  failed(message: string): void
}

/** Failures in a row, without showing anything in between, before giving up. */
const MAX_FAILURES = 5

/** Decodes pictures, given in order, and hands them on to be drawn in the same order. */
export class Screen {
  private events: ScreenEvents
  private decoder?: VideoDecoder
  private config = ''
  private queue: Pending[] = []
  private needKeyframe = true
  private failures = 0

  constructor(events: ScreenEvents) {
    this.events = events
  }

  show(picture: Picture): void {
    const { video, keyframe, seq } = picture
    if (this.needKeyframe && !(keyframe && video.length)) {
      this.events.skipped(seq)
      return
    }
    try {
      const pending: Pending = { picture, pixels: unpackExact(picture.tiles, picture.exact) }
      if (video.length) {
        if (keyframe) this.prepare(picture)
        this.decoder!.decode(new EncodedVideoChunk({ type: keyframe ? 'key' : 'delta', timestamp: seq, data: video }))
      }
      this.needKeyframe = false
      this.queue.push(pending)
      if (picture.still.length) this.decodeStill(pending)
      this.advance()
    } catch (e) {
      this.lose(e)
    }
  }

  close(): void {
    this.reset()
  }

  /** Makes sure the decoder suits what starts with this keyframe. */
  private prepare({ video, width, height }: Picture): void {
    const codec = codecOf(video)
    const config = `${codec} ${width}x${height}`
    if (this.decoder?.state === 'configured' && this.config === config) return
    const decoder = new VideoDecoder({
      output: (frame) => this.decoded(frame),
      error: (e) => this.decoder === decoder && this.lose(e),
    })
    decoder.configure({ codec, codedWidth: width, codedHeight: height, optimizeForLatency: true })
    // The old one may still have pictures to hand over.
    const old = this.decoder
    if (old?.state === 'configured') {
      const close = () => old.state !== 'closed' && old.close()
      old.flush().then(close, close)
    }
    this.decoder = decoder
    this.config = config
  }

  private decoded(frame: VideoFrame): void {
    const pending = this.queue.find((p) => p.picture.seq === frame.timestamp)
    if (!pending) {
      frame.close()
      return
    }
    pending.frame = frame
    this.advance()
  }

  private decodeStill(pending: Pending): void {
    const file = new Blob([pending.picture.still as Uint8Array<ArrayBuffer>], { type: 'image/jpeg' })
    createImageBitmap(file, { colorSpaceConversion: 'none' }).then(
      (image) => {
        if (!this.queue.includes(pending)) return image.close()
        pending.image = image
        this.advance()
      },
      (e) => this.queue.includes(pending) && this.lose(e),
    )
  }

  /** Hands on everything whose turn it is. */
  private advance(): void {
    for (let p; (p = this.queue[0]) && (p.frame || !p.picture.video.length) && (p.image || !p.picture.still.length); this.queue.shift()) {
      const { seq, width, height, moves, changed, stills } = p.picture
      this.failures = 0
      this.events.paint({ seq, width, height, moves, frame: p.frame, changed, image: p.image, stills, pixels: p.pixels })
    }
  }

  private lose(e: unknown): void {
    console.warn('Slipstream: decoding failed', e)
    const unseen = this.queue.at(-1)?.picture.seq
    this.reset()
    if (++this.failures >= MAX_FAILURES) {
      this.events.failed(`This browser can't decode the video: ${e instanceof Error ? e.message : e}`)
      return
    }
    if (unseen !== undefined) this.events.skipped(unseen)
    this.events.lost()
  }

  private reset(): void {
    for (const p of this.queue) {
      p.frame?.close()
      p.image?.close()
    }
    this.queue = []
    if (this.decoder && this.decoder.state !== 'closed') this.decoder.close()
    this.decoder = undefined
    this.config = ''
    this.needKeyframe = true
  }
}

/** The codec string for a keyframe, from its sequence parameter set. */
export function codecOf(video: Uint8Array): string {
  for (let i = 0; i + 6 < video.length; i++) {
    if (video[i] === 0 && video[i + 1] === 0 && video[i + 2] === 1 && (video[i + 3]! & 0x1f) === 7) {
      // The profile, its constraints and the level.
      const hex = [...video.subarray(i + 4, i + 7)].map((b) => b.toString(16).padStart(2, '0'))
      return `avc1.${hex.join('')}`
    }
  }
  throw new Error('Keyframe without its parameters')
}
