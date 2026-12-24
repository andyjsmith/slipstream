// KeyboardEvent.code to Linux key codes (input-event-codes.h). Both stand for
// a place on the keyboard; the layout is up to the desktop.

const KEYS: Record<string, number> = {
  Escape: 1, Minus: 12, Equal: 13, Backspace: 14, Tab: 15, BracketLeft: 26, BracketRight: 27, Enter: 28,
  ControlLeft: 29, Semicolon: 39, Quote: 40, Backquote: 41, ShiftLeft: 42, Backslash: 43, Comma: 51, Period: 52,
  Slash: 53, ShiftRight: 54, NumpadMultiply: 55, AltLeft: 56, Space: 57, CapsLock: 58, NumLock: 69, ScrollLock: 70,
  Numpad7: 71, Numpad8: 72, Numpad9: 73, NumpadSubtract: 74, Numpad4: 75, Numpad5: 76, Numpad6: 77, NumpadAdd: 78,
  Numpad1: 79, Numpad2: 80, Numpad3: 81, Numpad0: 82, NumpadDecimal: 83, IntlBackslash: 86, F11: 87, F12: 88,
  IntlRo: 89, Convert: 92, KanaMode: 93, NonConvert: 94, NumpadEnter: 96, ControlRight: 97, NumpadDivide: 98,
  PrintScreen: 99, AltRight: 100, Home: 102, ArrowUp: 103, PageUp: 104, ArrowLeft: 105, ArrowRight: 106, End: 107,
  ArrowDown: 108, PageDown: 109, Insert: 110, Delete: 111, AudioVolumeMute: 113, AudioVolumeDown: 114,
  AudioVolumeUp: 115, NumpadEqual: 117, Pause: 119, NumpadComma: 121, Lang1: 122, Lang2: 123, IntlYen: 124,
  MetaLeft: 125, MetaRight: 126, ContextMenu: 127, MediaTrackNext: 163, MediaPlayPause: 164, MediaTrackPrevious: 165,
}
// Rows of keys that are numbered one after the other.
for (const [first, codes] of [
  [2, '1234567890'.split('').map((d) => `Digit${d}`)],
  [16, 'QWERTYUIOP'.split('').map((l) => `Key${l}`)],
  [30, 'ASDFGHJKL'.split('').map((l) => `Key${l}`)],
  [44, 'ZXCVBNM'.split('').map((l) => `Key${l}`)],
  [59, Array.from({ length: 10 }, (_, i) => `F${i + 1}`)],
  [183, Array.from({ length: 12 }, (_, i) => `F${i + 13}`)],
] as const) {
  codes.forEach((code, i) => (KEYS[code] = first + i))
}

/** The Linux code for a KeyboardEvent.code, or undefined for a key it doesn't know. */
export const linuxKey = (code: string): number | undefined => KEYS[code]
