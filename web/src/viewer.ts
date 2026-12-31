import { cursorStyle } from './cursor.ts'
import { linuxKey } from './keys.ts'
import { Painter } from './painter.ts'
import { GlPainter } from './painter_gl.ts'
import { filesOf, plain } from './pick.ts'
import { Player, type PlayerStatus } from './player.ts'
import { Close, MAX_CLIPBOARD, type Accepts, type ClientMessage, type Mode, type MouseButton, type RemoteFile, type Settings, type Size } from './protocol.ts'
import type { Destination, LocalFile, Transfer } from './transfers.ts'
import type { FromWorker, Stats, ToWorker } from './worker.ts'

/** Pictures per second until the screen's own rate is known, and at least. */
const MIN_FPS = 60
const MAX_FPS = 240

/** MouseEvent.button to Slipstream's. */
const BUTTONS: MouseButton[] = ['left', 'middle', 'right', 'back', 'forward']

/** What a wheel notch is in Slipstream, and in browsers that count in pixels or lines. */
const NOTCH = 120
const NOTCH_PIXELS = 100
const NOTCH_LINES = 3

/** Milliseconds the browser gets to hand over the clipboard. */
const PASTE_WAIT = 200
/** Milliseconds until the remote desktop has the text, before the key that pastes it. */
const TEXT_WAIT = 50

export interface VideoSettings {
  /** Highest frame rate; 0 follows the refresh rate of the user's screen. */
  fps: number
  /** Sharpness of moving pictures, 1 to 100. */
  quality: number
  /** Megabits per second; 0 lets the host decide. */
  bitrateMbps: number
  /** Resend areas that stopped changing without loss. */
  exact: boolean
  /** What matters most: the highest frame rate, less work for the host, or as few bytes as possible. */
  mode: Mode
  /** Whether the desktop takes the size of the page or keeps its own. `auto` keeps it on computers with real monitors. */
  size: Size
}

export interface AudioSettings {
  /** Muted sound isn't sent at all. */
  muted: boolean
  /** 0 to 1. */
  volume: number
}

export interface ViewerOptions {
  /** The websocket that the bridge serves, as ws:// or wss://. */
  url: string
  /** Where to draw. It gets the size of the remote screen; scale it with CSS. Without one, `canvas` has a new one. */
  canvas?: HTMLCanvasElement
  video?: Partial<VideoSettings>
  audio?: Partial<AudioSettings>
  /**
   * On Ctrl+V, send what is on this computer's clipboard first: text, an image, or files. The browser doesn't ask the
   * user for this. True unless set.
   */
  paste?: boolean
}

/** Files that were copied on the remote desktop. They stay there until `download` is called. */
export interface FileOffer {
  id: number
  files: RemoteFile[]
  /** Bytes of all files together. */
  total: number
  /** Fetches them. The `downloaded` event has the result. */
  download(): void
}

export interface ViewerEvents {
  /** Logged in. `host` is the computer's name, and `desktop` what it runs. */
  connected?(info: { host: string; desktop: string }): void
  /** The remote screen has this size now, and the canvas as well. */
  resized?(size: { width: number; height: number }): void
  /**
   * The connection is over; what it showed last stays on the canvas. `code` is one of Close's, or undefined if the
   * connection just ended. With `lost` it was the other end or the network, so another try may work.
   */
  closed?(end: { code: number | undefined; reason: string; lost: boolean }): void
  /** Text was copied on the remote desktop. */
  clipboard?(text: string): void
  /** An image was copied on the remote desktop. It is only sent if there is a function for this event. */
  clipboardImage?(png: Blob): void
  /**
   * Files were copied on the remote desktop, or with null, the last ones are no longer there. Only sent if there is a
   * function for this event.
   */
  files?(offer: FileOffer | null): void
  /** Files that were fetched: the file itself, or a ZIP archive with several files and folders. */
  downloaded?(file: { name: string; content: Blob }): void
  /** What the remote desktop takes. Before this, nothing. */
  accepts?(what: Accepts): void
  /** A transfer goes on. Comes several times per second. */
  transfer?(t: Transfer): void
  /** A transfer is over. Without an error, it worked or was canceled. */
  transferEnded?(t: Transfer, error: string | undefined): void
  /** Files are being dragged over the canvas, or no longer are. */
  dragging?(over: boolean): void
  /** `blocked` means that the browser only allows sound once the user does something: call `resumeAudio` then. */
  audio?(status: PlayerStatus): void
  /** What happened in the last second. */
  stats?(stats: Stats): void
}

/** Why this browser can't show a remote desktop, or undefined if it can. */
export function unsupported(): 'insecure' | 'no-decoder' | undefined {
  // Browsers only decode video on HTTPS pages, and on localhost.
  if (!window.isSecureContext) return 'insecure'
  return typeof VideoDecoder === 'undefined' ? 'no-decoder' : undefined
}

/** Shows a remote desktop on a canvas, and sends it the mouse and keyboard while that has the focus. */
export class Viewer {
  readonly canvas: HTMLCanvasElement
  private events: ViewerEvents
  private worker: Worker
  private painter: Painter | GlPainter
  private player?: Player
  private video: VideoSettings
  private audio: AudioSettings
  /** Pictures per second when it's up to us. */
  private rate = MIN_FPS
  private stopInput = new AbortController()
  /** Parts of a wheel unit not sent yet. */
  private wheel = { x: 0, y: 0 }
  private connected = false
  private over = false
  private accepts: Accepts = { images: false, files: false, drops: false }
  private transfers = new Map<number, Transfer>()
  private nextTransfer = 1
  private paste: boolean
  /** Keys that wait until the clipboard was sent. */
  private held: (() => void)[] | undefined
  /** The remote clipboard has something newer than this computer's. */
  private remoteNewer = false

  constructor(options: ViewerOptions, events: ViewerEvents = {}) {
    this.events = events
    this.video = { fps: 0, quality: 75, bitrateMbps: 0, exact: true, mode: 'speed', size: 'auto', ...options.video }
    this.audio = { muted: false, volume: 1, ...options.audio }
    this.paste = options.paste ?? true
    this.canvas = options.canvas ?? document.createElement('canvas')
    this.canvas.tabIndex = 0
    this.canvas.style.touchAction = 'none'
    this.painter = GlPainter.on(this.canvas, () => this.send({ type: 'requestKeyframe' })) ?? new Painter(this.canvas)
    this.listen()

    this.worker = new Worker(new URL('./worker.js', import.meta.url), { type: 'module' })
    this.worker.onmessage = (e: MessageEvent<FromWorker>) => this.over || this.receive(e.data)
    this.worker.onerror = () => this.end({ code: Close.error, reason: "Couldn't start the Slipstream client", lost: false })
    this.post({ type: 'start', url: options.url, settings: this.settings(), takes: { images: !!events.clipboardImage, files: !!events.files } })
    void this.followRefreshRate()
  }

  /** Ends the connection, without an event. */
  close(): void {
    if (this.over) return
    this.over = true
    this.stopInput.abort()
    this.player?.close()
    this.post({ type: 'stop' })
    // Gives the worker time to say goodbye.
    setTimeout(() => this.worker.terminate(), 1000)
    this.canvas.style.cursor = ''
  }

  focus(): void {
    this.canvas.focus({ preventScroll: true })
  }

  setVideo(video: Partial<VideoSettings>): void {
    this.video = { ...this.video, ...video }
    this.sendSettings()
  }

  setAudio(audio: Partial<AudioSettings>): void {
    const { muted } = this.audio
    this.audio = { ...this.audio, ...audio }
    this.player?.setVolume(this.audio.muted ? 0 : this.audio.volume)
    if (this.audio.muted !== muted) this.sendSettings()
  }

  /** Starts sound that the browser blocked. Call it when the user does something on the page. */
  resumeAudio(): void {
    this.player?.resume()
  }

  /** Asks for another size of the remote screen. The desktop may choose another one: see `resized`. */
  resize(width: number, height: number): void {
    this.send({ type: 'resize', width: Math.round(width), height: Math.round(height) })
  }

  /** Puts text on the remote clipboard. */
  sendClipboard(text: string): void {
    if (new TextEncoder().encode(text).length > MAX_CLIPBOARD) throw new Error('That is too much text for the clipboard')
    this.send({ type: 'clipboard', text })
  }

  /** Puts an image on the remote clipboard, as a PNG file. */
  sendImage(png: Blob): number {
    const id = this.nextTransfer++
    this.post({ type: 'sendImage', id, png })
    return id
  }

  /**
   * Sends files into the downloads of the remote user, or puts them on the remote clipboard. Returns a number for
   * `cancel`. Files that are dropped on the canvas are sent without this.
   */
  sendFiles(files: Iterable<File>, to: Destination = 'downloads'): number {
    return this.sendList(plain(files), to)
  }

  /** Ends a transfer. */
  cancel(id: number): void {
    this.post({ type: 'cancel', id })
  }

  /** Presses a key or lets it go, given as a KeyboardEvent.code. Returns false for one that has no counterpart. */
  sendKey(code: string, pressed: boolean): boolean {
    const key = linuxKey(code)
    if (key === undefined) return false
    const send = () => this.send({ type: 'key', code: key, pressed })
    if (this.held) this.held.push(send)
    else send()
    return true
  }

  /** Lets go of all keys and buttons. */
  releaseAll(): void {
    this.held = undefined
    this.pasting = undefined
    this.send({ type: 'releaseAll' })
  }

  private sendList(files: LocalFile[], to: Destination): number {
    const id = this.nextTransfer++
    this.post({ type: 'sendFiles', id, files, to })
    return id
  }

  private settings(): Settings {
    return { ...this.video, fps: this.video.fps || this.rate, audio: !this.audio.muted }
  }

  private sendSettings(): void {
    this.send({ type: 'settings', settings: this.settings() })
  }

  private send(message: ClientMessage): void {
    if (this.connected && !this.over) this.post({ type: 'send', message })
  }

  private post(m: ToWorker): void {
    this.worker.postMessage(m)
  }

  /** Asks for as many pictures as this screen shows, which also makes each come sooner. */
  private async followRefreshRate(): Promise<void> {
    const rate = await refreshRate()
    if (!rate) return
    this.rate = Math.min(MAX_FPS, Math.max(MIN_FPS, rate))
    if (!this.video.fps) this.sendSettings()
  }

  private receive(m: FromWorker): void {
    switch (m.type) {
      case 'connected':
        this.connected = true
        // They may have changed since the worker was given them.
        this.sendSettings()
        this.events.connected?.({ host: m.host, desktop: m.desktop })
        break
      case 'paint': {
        const { seq, width, height } = m.paint
        if (this.painter.paint(m.paint)) this.events.resized?.({ width, height })
        this.post({ type: 'shown', seq })
        break
      }
      case 'stats':
        this.events.stats?.(m.stats)
        break
      case 'cursor':
        this.canvas.style.cursor = cursorStyle(m.image)
        break
      case 'sound':
        if (this.audio.muted) break
        this.player ??= new Player(this.audio.volume, (status) => this.events.audio?.(status))
        this.player.play(m.piece)
        break
      case 'clipboard':
        this.remoteNewer = true
        this.events.clipboard?.(m.text)
        break
      case 'image':
        this.remoteNewer = true
        this.events.clipboardImage?.(m.png)
        break
      case 'offered': {
        this.remoteNewer = true
        const { id, files, total } = m
        this.events.files?.({ id, files, total, download: () => this.over || this.post({ type: 'download', id }) })
        break
      }
      case 'withdrawn':
        this.events.files?.(null)
        break
      case 'received':
        this.events.downloaded?.({ name: m.name, content: m.content })
        break
      case 'accepts':
        this.accepts = m.accepts
        this.events.accepts?.(m.accepts)
        break
      case 'transfer':
        this.transfers.set(m.transfer.id, m.transfer)
        this.events.transfer?.(m.transfer)
        break
      case 'transferEnded':
        this.transfers.delete(m.transfer.id)
        this.events.transferEnded?.(m.transfer, m.error)
        if (m.transfer.id === this.pasting) this.letGo()
        break
      case 'closed':
        this.end({ code: m.code, reason: m.reason, lost: m.lost })
        break
    }
  }

  private end(why: { code: number | undefined; reason: string; lost: boolean }): void {
    if (this.over) return
    this.close()
    for (const t of this.transfers.values()) this.events.transferEnded?.(t, 'The connection was lost')
    this.transfers.clear()
    this.events.closed?.(why)
  }

  /** The transfer that keys wait for. */
  private pasting: number | undefined

  /** Holds back the keys until the clipboard was sent. The browser hands it over in an event right after the key. */
  private holdForPaste(): void {
    if (this.held) return
    this.held = []
    setTimeout(() => this.pasting === undefined && this.letGo(), PASTE_WAIT)
  }

  private letGo(): void {
    const keys = this.held
    this.held = undefined
    this.pasting = undefined
    for (const k of keys ?? []) k()
  }

  private pasted(e: ClipboardEvent): void {
    if (!this.held || !e.clipboardData) return
    e.preventDefault()
    // What is here is older than what was copied there: the user wants that.
    if (this.remoteNewer) return this.letGo()
    const text = e.clipboardData.getData('text/plain')
    const files = [...e.clipboardData.files]
    const image = files.length === 1 && files[0]!.type === 'image/png' ? files[0]! : undefined
    if (text) {
      if (new TextEncoder().encode(text).length <= MAX_CLIPBOARD) this.send({ type: 'clipboard', text })
    } else if (image && this.accepts.images) this.pasting = this.sendImage(image)
    else if (files.length && this.accepts.files) this.pasting = this.sendFiles(files, 'clipboard')
    if (this.pasting === undefined) setTimeout(() => this.letGo(), TEXT_WAIT)
  }

  private listen(): void {
    const { canvas } = this
    const { signal } = this.stopInput
    const on = <K extends keyof HTMLElementEventMap>(type: K, handler: (e: HTMLElementEventMap[K]) => void) =>
      canvas.addEventListener(type, handler, { signal, passive: false })

    const move = (e: PointerEvent) => {
      const r = canvas.getBoundingClientRect()
      if (!r.width || !r.height) return
      const place = (at: number, size: number) => Math.round(Math.min(1, Math.max(0, at / size)) * 65535)
      this.send({ type: 'mouseMove', x: place(e.clientX - r.left, r.width), y: place(e.clientY - r.top, r.height) })
    }
    // Pointer events only say when the first button goes down and the last
    // one goes up; mouse events tell of each.
    on('pointermove', move)
    on('pointerdown', (e) => {
      canvas.setPointerCapture(e.pointerId)
      move(e)
    })
    const button = (e: MouseEvent, pressed: boolean) => {
      e.preventDefault()
      const b = BUTTONS[e.button]
      if (b) this.send({ type: 'mouseButton', button: b, pressed })
    }
    on('mousedown', (e) => {
      this.focus()
      button(e, true)
    })
    on('mouseup', (e) => button(e, false))
    on('contextmenu', (e) => e.preventDefault())
    // Firefox goes back and forward on these otherwise.
    on('auxclick', (e) => e.preventDefault())
    on('wheel', (e) => {
      e.preventDefault()
      const unit = NOTCH / (e.deltaMode === WheelEvent.DOM_DELTA_PIXEL ? NOTCH_PIXELS : NOTCH_LINES)
      this.wheel.x += e.deltaX * unit
      this.wheel.y += e.deltaY * unit
      const [dx, dy] = [Math.trunc(this.wheel.x), Math.trunc(this.wheel.y)]
      this.wheel.x -= dx
      this.wheel.y -= dy
      if (dx || dy) this.send({ type: 'wheel', dx, dy })
    })

    const files = (e: DragEvent) => e.dataTransfer?.types.includes('Files')
    let dragging = false
    const drag = (over: boolean) => {
      if (over !== dragging) this.events.dragging?.(over)
      dragging = over
    }
    for (const type of ['dragenter', 'dragover'] as const) {
      on(type, (e) => {
        if (!files(e)) return
        // Without this, the browser would leave the page and open the file.
        e.preventDefault()
        e.dataTransfer!.dropEffect = this.accepts.drops ? 'copy' : 'none'
        drag(this.accepts.drops)
      })
    }
    on('dragleave', () => drag(false))
    on('drop', (e) => {
      drag(false)
      if (!files(e)) return
      e.preventDefault()
      this.focus()
      if (!this.accepts.drops) return
      const id = this.nextTransfer++
      filesOf(e.dataTransfer!).then(
        (files) => this.over || this.post({ type: 'sendFiles', id, files, to: 'downloads' }),
        () => this.events.transferEnded?.({ id, name: 'Files', sending: true, done: 0, total: 0 }, 'Cannot read these files'),
      )
    })
    window.addEventListener('paste', (e) => this.pasted(e), { signal })
    // Something may be copied elsewhere meanwhile, or on this page.
    window.addEventListener('focus', () => (this.remoteNewer = false), { signal })
    window.addEventListener('copy', () => (this.remoteNewer = false), { signal })

    on('keydown', (e) => {
      if (linuxKey(e.code) === undefined) return
      // The volume keys always work here too. What is heard comes from here, so once is enough.
      if (e.code.startsWith('AudioVolume') && !this.audio.muted) return
      // The browser only hands over the clipboard if it gets this key.
      if (this.paste && e.code === 'KeyV' && e.ctrlKey && !e.altKey && !e.metaKey && !e.repeat) this.holdForPaste()
      else e.preventDefault()
      // The remote desktop repeats keys that are held by itself.
      if (!e.repeat) this.sendKey(e.code, true)
    })
    on('keyup', (e) => {
      if (!this.sendKey(e.code, false)) return
      e.preventDefault()
      // macOS doesn't tell of keys let go while Command is held.
      if (e.code.startsWith('Meta')) this.releaseAll()
    })
    on('blur', () => this.releaseAll())
    window.addEventListener('blur', () => this.releaseAll(), { signal })
    // Browsers block sound until the user has done something on the page.
    for (const type of ['pointerdown', 'keydown']) {
      window.addEventListener(type, () => this.resumeAudio(), { capture: true, signal })
    }
  }
}

/** How often this screen shows a new picture; undefined if the page isn't visible. */
function refreshRate(): Promise<number | undefined> {
  const FRAMES = 20
  return new Promise((resolve) => {
    if (document.visibilityState !== 'visible') return resolve(undefined)
    const times: number[] = []
    const frame = (now: number) => {
      times.push(now)
      if (times.length <= FRAMES) {
        requestAnimationFrame(frame)
        return
      }
      // Frames that the page missed are longer; the middle one isn't.
      const gaps = times.slice(1).map((t, i) => t - times[i]!).sort((a, b) => a - b)
      const usual = gaps.filter((g) => g < gaps[FRAMES >> 1]! * 1.5)
      resolve(Math.round((1000 * usual.length) / usual.reduce((a, b) => a + b, 0)))
    }
    requestAnimationFrame(frame)
  })
}
