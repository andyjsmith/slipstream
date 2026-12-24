import type { Picture } from './protocol.ts'

/**
 * Puts pictures back in order. Each has a stream of its own, so a small one
 * can overtake a large one.
 */
export class Order {
  private waiting = new Map<number, Picture>()
  private next?: number
  private skipping = false

  /** Takes in a picture. Returns those whose turn it is now. */
  add(p: Picture): Picture[] {
    if (this.next !== undefined && p.seq < this.next) return []
    this.waiting.set(p.seq, p)
    if (this.next === undefined || this.skipping) {
      // Nothing can be decoded before a keyframe.
      const keys = [...this.waiting.values()].filter((w) => w.keyframe).map((w) => w.seq)
      if (!keys.length) return []
      this.next = Math.min(...keys)
      this.skipping = false
      for (const seq of this.waiting.keys()) if (seq < this.next) this.waiting.delete(seq)
    }
    const ready: Picture[] = []
    for (let w; (w = this.waiting.get(this.next)); this.next++) {
      this.waiting.delete(this.next)
      ready.push(w)
    }
    return ready
  }

  /** A picture will never come: goes on with the next keyframe. */
  skip(): void {
    this.skipping = true
  }
}
