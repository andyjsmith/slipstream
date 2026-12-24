// Sound comes in packets of 5 ms: a 32-bit counter, then 16-bit samples at
// 48 kHz, left and right taking turns.

export const SAMPLE_RATE = 48000
const PER_PACKET = 240
const PACKET_BYTES = 4 + PER_PACKET * 4
/** Packets that are played as one piece, to have less to schedule. */
const PER_PIECE = 4
/** Lost packets to fill with silence. After more, playing just goes on. */
const MAX_GAP = 20
const SCALE = 1 / 32768

export interface Piece {
  left: Float32Array<ArrayBuffer>
  right: Float32Array<ArrayBuffer>
}

/** Puts packets together into pieces to play. */
export class SoundJoiner {
  private next: number | undefined
  private piece = newPiece()
  private filled = 0

  /** Adds a packet. Returns the pieces that are complete. */
  add(packet: Uint8Array): Piece[] {
    if (packet.length !== PACKET_BYTES) return []
    const data = new DataView(packet.buffer, packet.byteOffset, packet.length)
    const counter = data.getUint32(0, true)
    const out: Piece[] = []
    const missing = this.next === undefined ? 0 : (counter - this.next) >>> 0
    // Late ones have been played as silence already.
    if (missing > 0x7fffffff) return out
    for (let i = 0; missing <= MAX_GAP && i < missing; i++) this.advance(out)
    const { left, right } = this.piece
    for (let i = 0; i < PER_PACKET; i++) {
      left[this.filled + i] = data.getInt16(4 + i * 4, true) * SCALE
      right[this.filled + i] = data.getInt16(6 + i * 4, true) * SCALE
    }
    this.advance(out)
    this.next = (counter + 1) >>> 0
    return out
  }

  private advance(out: Piece[]): void {
    this.filled += PER_PACKET
    if (this.filled < PER_PACKET * PER_PIECE) return
    out.push(this.piece)
    this.piece = newPiece()
    this.filled = 0
  }
}

const newPiece = (): Piece => ({
  left: new Float32Array(PER_PACKET * PER_PIECE),
  right: new Float32Array(PER_PACKET * PER_PIECE),
})
