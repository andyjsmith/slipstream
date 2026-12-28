import type { Pixels } from './exact.ts'
import type { Paint } from './painter.ts'
import type { Move, Rect } from './protocol.ts'

/** An area to fill, and where in the source its pixels are. */
interface Part extends Rect {
  fromX: number
  fromY: number
}

const VERTEX = `#version 300 es
in vec2 place;
in vec2 offset;
uniform vec2 size;
flat out ivec2 shift;
void main() {
  gl_Position = vec4(place / size * 2.0 - 1.0, 0, 1);
  shift = ivec2(offset);
}`

// Pixels are taken as they are, so that nothing blends with what is next to it in the source.
const FRAGMENT = `#version 300 es
precision highp float;
precision highp int;
uniform sampler2D source;
flat in ivec2 shift;
out vec4 color;
void main() {
  color = vec4(texelFetch(source, ivec2(gl_FragCoord.xy) + shift, 0).rgb, 1);
}`

/** A picture on the graphics card, and what to draw to it with. */
interface Layer {
  texture: WebGLTexture
  target: WebGLFramebuffer
}

/**
 * Draws pictures with WebGL. Video stays on the graphics card on its way there. A 2D canvas has Firefox read every
 * picture back into memory, which takes 10 to 20 ms, during which the page stands still.
 *
 * The screen is kept in a texture whose first row is the top one, and copied to the canvas at the end.
 */
export class GlPainter {
  private canvas: HTMLCanvasElement
  private gl: WebGL2RenderingContext
  private screen!: Layer
  /** Holds moved areas on their way. */
  private lifted!: Layer
  private video!: WebGLTexture
  private image!: WebGLTexture
  private size!: WebGLUniformLocation | null

  private constructor(canvas: HTMLCanvasElement, gl: WebGL2RenderingContext, lost: () => void) {
    this.canvas = canvas
    this.gl = gl
    this.prepare()
    // The graphics card can be reset at any time, and forgets everything then.
    canvas.addEventListener('webglcontextlost', (e) => e.preventDefault())
    canvas.addEventListener('webglcontextrestored', () => {
      this.prepare()
      lost()
    })
  }

  /** Undefined if there is no graphics card that helps. `lost` is called when everything has to be sent again. */
  static on(canvas: HTMLCanvasElement, lost: () => void): GlPainter | undefined {
    if (!hasGraphicsCard()) return undefined
    // Pages may read the canvas at any time, for previews, so it has to keep what it shows.
    const gl = canvas.getContext('webgl2', {
      alpha: false, antialias: false, depth: false, preserveDrawingBuffer: true,
    })
    return gl ? new GlPainter(canvas, gl, lost) : undefined
  }

  /** Draws a picture. Returns whether it has another size than the last. */
  paint({ width, height, moves, frame, changed, image, stills, pixels }: Paint): boolean {
    const { gl } = this
    const resized = this.canvas.width !== width || this.canvas.height !== height
    if (resized) {
      this.canvas.width = width
      this.canvas.height = height
      this.fit()
    }
    gl.viewport(0, 0, width, height)
    if (moves.length) this.move(moves)
    if (frame) {
      this.load(this.video, frame)
      this.fill(changed.map((r) => ({ ...r, fromX: r.x, fromY: r.y })))
      frame.close()
    }
    if (image) {
      this.load(this.image, image)
      this.fill(stills)
      image.close()
    }
    if (pixels.length) this.put(pixels)
    // Canvases count rows from the bottom.
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER, this.screen.target)
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, null)
    gl.blitFramebuffer(0, 0, width, height, 0, height, width, 0, gl.COLOR_BUFFER_BIT, gl.NEAREST)
    return resized
  }

  private prepare(): void {
    const { gl } = this
    const program = gl.createProgram()
    for (const [type, text] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, FRAGMENT]] as const) {
      const shader = gl.createShader(type)!
      gl.shaderSource(shader, text)
      gl.compileShader(shader)
      gl.attachShader(program, shader)
    }
    gl.linkProgram(program)
    gl.useProgram(program)
    this.size = gl.getUniformLocation(program, 'size')
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer())
    for (const [name, at] of [['place', 0], ['offset', 8]] as const) {
      const place = gl.getAttribLocation(program, name)
      gl.enableVertexAttribArray(place)
      gl.vertexAttribPointer(place, 2, gl.FLOAT, false, 16, at)
    }
    // Colors are passed on as they are.
    gl.pixelStorei(gl.UNPACK_COLORSPACE_CONVERSION_WEBGL, gl.NONE)
    const layer = () => ({ texture: this.texture(), target: gl.createFramebuffer() })
    this.screen = layer()
    this.lifted = layer()
    this.video = this.texture()
    this.image = this.texture()
    this.fit()
  }

  private texture(): WebGLTexture {
    const { gl } = this
    const texture = gl.createTexture()
    gl.bindTexture(gl.TEXTURE_2D, texture)
    // Sizes are any, and there is only one level.
    for (const wrap of [gl.TEXTURE_WRAP_S, gl.TEXTURE_WRAP_T]) gl.texParameteri(gl.TEXTURE_2D, wrap, gl.CLAMP_TO_EDGE)
    for (const filter of [gl.TEXTURE_MIN_FILTER, gl.TEXTURE_MAG_FILTER]) gl.texParameteri(gl.TEXTURE_2D, filter, gl.NEAREST)
    return texture
  }

  /** Makes room for pictures of the canvas' size. */
  private fit(): void {
    const { gl } = this
    const { width, height } = this.canvas
    for (const { texture, target } of [this.screen, this.lifted]) {
      gl.bindTexture(gl.TEXTURE_2D, texture)
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, width, height, 0, gl.RGBA, gl.UNSIGNED_BYTE, null)
      gl.bindFramebuffer(gl.FRAMEBUFFER, target)
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, texture, 0)
    }
    gl.uniform2f(this.size, width, height)
  }

  private load(texture: WebGLTexture, source: VideoFrame | ImageBitmap): void {
    const { gl } = this
    gl.bindTexture(gl.TEXTURE_2D, texture)
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, source)
  }

  /** Fills areas of the screen from the texture that is bound. */
  private fill(parts: Part[]): void {
    const { gl } = this
    const corners = new Float32Array(parts.length * 6 * 4)
    let at = 0
    for (const { x, y, w, h, fromX, fromY } of parts) {
      for (const [right, down] of [[0, 0], [1, 0], [0, 1], [0, 1], [1, 0], [1, 1]] as const) {
        corners.set([x + right * w, y + down * h, fromX - x, fromY - y], at)
        at += 4
      }
    }
    gl.bufferData(gl.ARRAY_BUFFER, corners, gl.STREAM_DRAW)
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.screen.target)
    gl.drawArrays(gl.TRIANGLES, 0, parts.length * 6)
  }

  /** Goes by way of another texture: all areas show what was there before the first is written. */
  private move(moves: Move[]): void {
    const { gl } = this
    const x0 = Math.min(...moves.map((m) => m.fromX))
    const y0 = Math.min(...moves.map((m) => m.fromY))
    const x1 = Math.max(...moves.map((m) => m.fromX + m.w))
    const y1 = Math.max(...moves.map((m) => m.fromY + m.h))
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER, this.screen.target)
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, this.lifted.target)
    gl.blitFramebuffer(x0, y0, x1, y1, x0, y0, x1, y1, gl.COLOR_BUFFER_BIT, gl.NEAREST)
    gl.bindTexture(gl.TEXTURE_2D, this.lifted.texture)
    this.fill(moves)
  }

  private put(pixels: Pixels[]): void {
    const { gl } = this
    gl.bindTexture(gl.TEXTURE_2D, this.screen.texture)
    for (const { rgba, x, y, w, h } of pixels) gl.texSubImage2D(gl.TEXTURE_2D, 0, x, y, w, h, gl.RGBA, gl.UNSIGNED_BYTE, rgba)
  }
}

/** What WebGL calls itself where the processor does the drawing, which takes longer than a 2D canvas. */
export const SOFTWARE = /swiftshader|llvmpipe|softpipe|software|basic render|warp/i

/** Asks on a canvas of its own, because one that was used for WebGL is of no use for 2D anymore. */
function hasGraphicsCard(): boolean {
  const gl = document.createElement('canvas').getContext('webgl2', { failIfMajorPerformanceCaveat: true })
  if (!gl) return false
  // Browsers do not always count software as a caveat. Firefox tells without the extension, which it is retiring.
  const more = gl.getExtension('WEBGL_debug_renderer_info')
  const name = `${gl.getParameter(gl.RENDERER)} ${more ? gl.getParameter(more.UNMASKED_RENDERER_WEBGL) : ''}`
  gl.getExtension('WEBGL_lose_context')?.loseContext()
  return !SOFTWARE.test(name)
}
