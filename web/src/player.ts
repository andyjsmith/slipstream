import { SAMPLE_RATE, type Piece } from './sound.ts'

/** How far ahead of its clock playing starts, to bridge unevenness on the way. */
const LEAD_S = 0.06
/** With more than this waiting, some is skipped so that the sound isn't late. */
const MAX_LEAD_S = 0.25
/** After this long without sound, nothing is playing. */
const IDLE_MS = 1000

/** `blocked` is when the browser wants the user to do something on the page first. */
export type PlayerStatus = 'idle' | 'playing' | 'blocked'

/** Plays sound on the page. */
export class Player {
  // With the same rate as the sound, pieces join without clicks.
  private context = new AudioContext({ latencyHint: 'interactive', sampleRate: SAMPLE_RATE })
  private gain = this.context.createGain()
  private onStatus: (status: PlayerStatus) => void
  private status: PlayerStatus = 'idle'
  private playUntil = 0
  private idle: ReturnType<typeof setTimeout> | undefined
  private lastPiece = 0

  constructor(volume: number, onStatus: (status: PlayerStatus) => void) {
    this.onStatus = onStatus
    this.gain.connect(this.context.destination)
    this.setVolume(volume)
    this.context.addEventListener('statechange', () => {
      if (this.idle !== undefined) this.report()
    })
  }

  /** 0 to 1. */
  setVolume(volume: number): void {
    this.gain.gain.value = volume
  }

  /** Starts after the browser blocked it. Call it when the user does something. */
  resume(): void {
    this.context.resume().catch(() => {})
  }

  play({ left, right }: Piece): void {
    this.lastPiece = performance.now()
    if (this.idle === undefined) {
      // Works right away if the user has done something on the page before.
      this.resume()
      this.watchIdle(IDLE_MS)
    }
    this.report()
    // What comes while the clock stands still would only pile up.
    if (this.context.state !== 'running') return
    const buffer = this.context.createBuffer(2, left.length, SAMPLE_RATE)
    buffer.copyToChannel(left, 0)
    buffer.copyToChannel(right, 1)
    const now = this.context.currentTime
    if (this.playUntil < now) this.playUntil = now + LEAD_S
    else if (this.playUntil > now + MAX_LEAD_S) return
    const source = this.context.createBufferSource()
    source.buffer = buffer
    source.connect(this.gain)
    source.start(this.playUntil)
    this.playUntil += buffer.duration
  }

  close(): void {
    clearTimeout(this.idle)
    this.idle = undefined
    this.context.close().catch(() => {})
  }

  private watchIdle(ms: number): void {
    this.idle = setTimeout(() => {
      const left = this.lastPiece + IDLE_MS - performance.now()
      if (left > 0) {
        this.watchIdle(left)
        return
      }
      this.idle = undefined
      this.report()
    }, ms)
  }

  private report(): void {
    const status = this.idle === undefined ? 'idle' : this.context.state === 'running' ? 'playing' : 'blocked'
    if (status === this.status) return
    this.status = status
    this.onStatus(status)
  }
}
