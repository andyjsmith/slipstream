# slipstream-web

Shows a [Slipstream](https://github.com/andyjsmith/slipstream) remote desktop on a canvas in the browser. It needs a
server that forwards the host's data over a websocket, see [`bridge`](../bridge). How to use both:
[documentation](https://andyjsmith.github.io/slipstream/technical/web/).

| File | |
| --- | --- |
| `viewer.ts` | What applications use: puts everything below together, and sends input |
| `wire.ts` | Reads and writes [postcard](https://postcard.jamesmunns.com/wire-format)'s format |
| `protocol.ts` | The messages, and the version |
| `keys.ts` | `KeyboardEvent.code` to Linux key codes |
| `exact.ts` | Unpacks exact pixels |
| `order.ts` | Puts pictures back in order |
| `screen.ts` | Decodes pictures |
| `painter.ts` | Draws them on a canvas |
| `cursor.ts` | Makes a CSS cursor of the desktop's |
| `sound.ts`, `player.ts` | Put packets of sound together, and play them |
| `link.ts` | The websocket |
| `streams.ts` | Streams for files and images, and how much of them is on its way |
| `transfers.ts`, `zip.ts`, `pick.ts` | Send and receive files and images, archive several files, and find what was dropped |
| `worker.ts` | Runs all but `viewer.ts`, `pick.ts`, `painter.ts`, `cursor.ts`, and `player.ts` in a worker, off the page's own thread |

`npm test` checks the format against messages encoded by Slipstream itself, and `npm run build` writes `dist`.
