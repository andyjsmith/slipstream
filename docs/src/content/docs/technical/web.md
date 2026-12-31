---
title: Browser client
description: Show Slipstream desktops and VM consoles in a web application.
---

Slipstream has a client for web applications. It has two parts:

| Part | Runs in | Does |
| --- | --- | --- |
| `slipstream-web` (npm package) | The browser | Decodes and draws the picture, plays sound, and sends input |
| `github.com/andyjsmith/slipstream/bridge` (Go module) | Your web server | Logs in to the host and forwards its data over a websocket |

Browsers cannot open the QUIC connections that Slipstream uses, so your server must forward the data. The credentials stay on the server. Your server decides who can connect to which host.

## Requirements

- A current version of Firefox, Chrome, Edge, or Safari. Firefox and Chrome are tested.
- HTTPS. Browsers only decode video on secure pages and on `localhost`.
- The same protocol version on the host and in both parts. Use the same Slipstream release for all of them.

## Example

The [example](https://github.com/andyjsmith/slipstream/tree/main/bridge/example) is a complete server and page. It shows one host at `http://localhost:8080`:

```bash
cd web && npm ci && npm run build && cd ../bridge
SLIP_KEY=$(ssh myserver sudo slip-host --show-key) go run ./example -host myserver
```

If the host runs as a system service, it also needs an account: add `-user NAME`, and set `SLIP_PASSWORD`.

It has no login, so only use it on your own computer.

## Server

```
go get github.com/andyjsmith/slipstream/bridge
```

```go
func desktop(w http.ResponseWriter, r *http.Request) {
	// Check here that the user may connect.
	ws, err := websocket.Accept(w, r, nil) // github.com/coder/websocket
	if err != nil {
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), 20*time.Second)
	conn, err := bridge.Dial(ctx, bridge.Target{
		Addr:        "node1:47800",
		Fingerprint: fingerprint, // SHA-256 of the host's certificate
		Machine:     "101",       // a VM, or empty for the host's own desktop
		User:        "root@pam",
		Password:    password,
	})
	cancel()
	if err != nil {
		ws.Close(bridge.CloseStatus(err))
		return
	}
	conn.Serve(r.Context(), ws)
}
```

- **Fingerprint.** The connection fails with `bridge.ErrWrongHost` if the host has another certificate. The credentials are not sent in this case. On Proxmox, get the fingerprint from the API at `/nodes/NODE/certificates/info`.
- **Pairing key.** To log in with a [pairing key](/slipstream/viewer/connecting/) instead of a password, use `bridge.ParseKey` and set `Fingerprint` and `Token`.
- **Memory.** `Serve` limits how much data it holds for each transfer. A slow browser or host slows the transfer down, not the mouse or the picture.
- **Origin.** `websocket.Accept` refuses connections from pages of other sites. Do not turn this off.

## Browser

Each release includes the package as `slipstream-web-VERSION.tgz`. It is not published on npm. Install it from the release:

```
npm install https://github.com/andyjsmith/slipstream/releases/download/vVERSION/slipstream-web-VERSION.tgz
```

```js
import { Viewer, unsupported } from 'slipstream-web'

if (unsupported()) throw new Error('This browser cannot show remote desktops')

const viewer = new Viewer({ url: 'wss://example.com/desktop' }, {
  connected: ({ host }) => (document.title = host),
  closed: ({ reason, lost }) => console.log(reason, lost),
})
document.body.append(viewer.canvas)
viewer.focus()
```

### Usage notes

- **Size.** The canvas has the size of the remote screen. Scale it with CSS. `viewer.resize(width, height)` requests another size, which computers with a real monitor ignore unless `size` is `'viewer'`. The `resized` event reports the actual size.
- **Input.** The viewer sends mouse and keyboard input while the canvas has the focus. Browsers keep some shortcuts for themselves, such as Ctrl+W. Send these with `viewer.sendKey(code, pressed)`.
- **Sound.** Browsers block sound until the user clicks or presses a key on the page. The viewer then starts it. The `audio` event reports whether sound is blocked.
- **Clipboard.** The `clipboard` event contains text copied on the remote desktop. `viewer.sendClipboard(text)` sends text to it. The `clipboardImage` event contains a copied image as a PNG file, and `viewer.sendImage(png)` sends one. Your application writes to the browser's clipboard. Firefox only allows this shortly after a click or key press.
- **Pasting.** When the user presses Ctrl+V, the viewer first sends the clipboard of the user's computer: text, an image, or files. Browsers do not ask for permission for this. It does not replace something that was copied on the remote desktop more recently. To turn this off, set the option `paste: false`.
- **Sending files.** Files and folders dropped on the canvas go to the remote user's downloads. `viewer.sendFiles(files)` does the same with files from an `<input>` element. With `'clipboard'` as the second argument, it puts them on the remote clipboard. The `transfer` event reports the progress, `transferEnded` the result, and `viewer.cancel(id)` ends a transfer. The `dragging` event reports when files are dragged over the canvas.
- **Receiving files.** When files are copied on the remote desktop, the `files` event contains their names and sizes. They stay on the host until you call `download()`, for example when the user clicks a button. The `downloaded` event then contains the file, or a ZIP archive if there are several files or a folder. The limit is 512 MB.
- **Reconnecting.** The viewer does not reconnect. If `lost` is true in the `closed` event, create a new `Viewer` to try again.
- **Settings.** `setVideo` and `setAudio` change the frame rate, quality, bandwidth, performance mode (`mode`: `'speed'`, `'lowCpu'`, `'lowBandwidth'`), desktop size (`size`: `'auto'`, `'viewer'`, or `'host'`), and volume while connected. By default, the frame rate follows the user's screen.

Printing, USB devices, the microphone, the camera, and multiple screens are not supported.

### Bundlers

The viewer decodes video in a worker, which it loads from `worker.js` next to its own file. Vite and webpack 5 include this file automatically. Vite's development server also needs this setting:

```js
// vite.config.js
export default { optimizeDeps: { exclude: ['slipstream-web'] } }
```

Without a bundler, serve the package's `dist` folder.

## License

Both parts are licensed under MIT. The npm package contains [zstddec](https://github.com/donmccurdy/zstddec-wasm), licensed under MIT and BSD.
