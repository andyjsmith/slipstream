import type { Pixels } from './exact.ts'
import type { Move, Rect, StillPart } from './protocol.ts'

/** What to change on the canvas for one picture. */
export interface Paint {
  seq: number
  width: number
  height: number
  /** Areas to copy within the canvas, before the rest. */
  moves: Move[]
  /** The whole picture as the video has it, of which only `changed` counts. */
  frame?: VideoFrame
  changed: Rect[]
  /** Small changes, each of whose parts belongs somewhere else. */
  image?: ImageBitmap
  stills: StillPart[]
  /** Exact pixels, which go on top. */
  pixels: Pixels[]
}

/**
 * Draws pictures on a canvas of the page, where there is no graphics card for GlPainter.
 *
 * The worker could draw on it by itself (transferControlToOffscreen), but then
 * Firefox 162 sometimes froze for ten seconds when a screenshot was taken
 * while the page was reading the canvas as well, as previews do.
 */
export class Painter {
  private canvas: HTMLCanvasElement
  private context: CanvasRenderingContext2D
  /** Holds moved areas on their way. */
  private lifted?: CanvasRenderingContext2D

  constructor(canvas: HTMLCanvasElement) {
    this.canvas = canvas
    const context = canvas.getContext('2d', { alpha: false })
    if (!context) throw new Error("This browser can't draw on a canvas")
    this.context = context
  }

  /** Draws a picture. Returns whether it has another size than the last. */
  paint({ width, height, moves, frame, changed, image, stills, pixels }: Paint): boolean {
    const resized = this.canvas.width !== width || this.canvas.height !== height
    if (resized) {
      this.canvas.width = width
      this.canvas.height = height
    }
    if (moves.length) this.move(moves)
    if (frame) {
      this.paintVideo(frame, changed, width * height)
      frame.close()
    }
    if (image) {
      for (const { x, y, w, h, fromX, fromY } of stills) this.context.drawImage(image, fromX, fromY, w, h, x, y, w, h)
      image.close()
    }
    for (const { rgba, w, h, x, y } of pixels) this.context.putImageData(new ImageData(rgba, w, h), x, y)
    return resized
  }

  /** Goes by way of another canvas: all areas show what was there before the first is written. */
  private move(moves: Move[]): void {
    const { width, height } = this.canvas
    this.lifted ??= document.createElement('canvas').getContext('2d', { alpha: false })!
    const { canvas } = this.lifted
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width
      canvas.height = height
    }
    for (const { fromX, fromY, w, h } of moves) this.lifted.drawImage(this.canvas, fromX, fromY, w, h, fromX, fromY, w, h)
    for (const { x, y, w, h, fromX, fromY } of moves) this.context.drawImage(canvas, fromX, fromY, w, h, x, y, w, h)
  }

  private paintVideo(frame: VideoFrame, changed: Rect[], area: number): void {
    const c = this.context
    if (changed.length === 1 && changed[0]!.w * changed[0]!.h === area) {
      c.drawImage(frame, 0, 0)
      return
    }
    // Everything else has to stay: it may show exact pixels already.
    c.save()
    c.beginPath()
    for (const { x, y, w, h } of changed) c.rect(x, y, w, h)
    c.clip()
    c.drawImage(frame, 0, 0)
    c.restore()
  }
}
