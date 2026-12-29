---
title: Building from source
description: Build, package, test, and benchmark Slipstream.
---

All source code is in [one repository](https://github.com/andyjsmith/slipstream). Most of it is written in Rust. Most builds run in containers with the required dependencies.

## Linux

With Docker:

```bash
scripts/dev.sh cargo build --release
```

This uses the `slip-dev` image, which `scripts/demo.sh start` creates. To build without a container, install the packages listed in `docker/dev.Dockerfile`.

## Windows

`scripts/windows.sh` cross-compiles from Linux or WSL with Docker and writes the output to `dist/`:

```bash
scripts/windows.sh host
```

Use `viewer` or `capi` (libslipstream) to build the other components.

The display driver must be built on Windows with the Visual Studio C++ tools:

```powershell
driver\build.ps1 -Out dist\display
```

## Phones and tablets

Both apps are thin. The connection, touch gestures, keys, and rendering are in `crates/mobile`, in Rust.

The Android app builds with Docker, on any computer. The result is in `dist/`:

```bash
scripts/android.sh
```

Without a key in `ANDROID_KEYSTORE`, each build is signed with a new one. Android then refuses to install it over an earlier build. See the beginning of `apps/android/build.sh`.

The iOS app requires a Mac with Xcode. This writes an unsigned `.ipa` to `dist/`:

```bash
apps/ios/build.sh
```

To run the app on your own device, run `./core.sh` and `xcodegen` in `apps/ios`, open `Slipstream.xcodeproj`, choose your team under **Signing & Capabilities**, and start it.

`apps/ios/build.sh test` goes through the app in the simulator. It connects to `crates/mobile/examples/test-host.rs`, a small host that plays a film and prints the input it gets.

## Packages

| Command | Output |
| --- | --- |
| `packaging/linux.sh deb`, `packaging/linux.sh rpm` | Host packages and the Proxmox package |
| `packaging/appimage.sh` | Linux viewer: AppImage, `.deb` and `.rpm` |
| `packaging/mac.sh` | macOS viewer |
| `scripts/android.sh` | Android viewer |
| `apps/ios/build.sh` | iOS viewer, not signed |
| `packaging/windows.sh` | Windows installers (requires NSIS) |
| `packaging/library.sh` | libslipstream archives |
| `packaging/web.sh` | Browser client, as an npm package (requires Node.js) |

These scripts expect the tools and paths set up in `.github/workflows/ci.yml`. The workflow builds all packages for each change. Linux packages are built for the processor they are built on. The workflow uses GitHub's arm64 machines for the arm64 packages and for the Windows on Arm viewer.

To create a release, push a tag `v…` that matches the version in `Cargo.toml`.

## Tests

```bash
scripts/dev.sh cargo test --workspace
```

Tests that need a desktop are skipped if none is available.

The browser client and its bridge have their own tests:

```bash
cd web && npm ci && npm test
cd bridge && go test ./...
```

They compare their messages with `bridge/testdata/vectors.json`. After a protocol change, update that file, then adapt `bridge` and `web`:

```bash
UPDATE=1 cargo test -p slip-proto --test vectors
```

### Real desktops

`scripts/test-desktops.sh` tests the current build on GNOME, KDE, XFCE, and Windows. Run it before each release:

```bash
scripts/test-desktops.sh
```

For each desktop, it connects a viewer and checks the clipboard in both directions (text, a large image, and files), dropped files, the frame rate of a full-screen animation, and that programs keep running after disconnecting. Name desktops to test only these, for example `scripts/test-desktops.sh gnome kde`.

It needs a Linux and a Windows test machine. The beginning of the script describes how to set them up. Do not run anything else on the computer during the test, because this lowers the frame rate.

## Demo environment

On Windows with WSL and Docker, you can run a Plasma desktop in a container and connect to it from Windows:

```bash
scripts/demo.sh start
```

```bash
scripts/demo.sh view
```

```bash
scripts/demo.sh stop
```

- `view` builds the viewer on first use, which requires Rust for Windows.
- To limit the desktop to four CPUs, run `SLIP_CPUS=0-3 scripts/demo.sh start`.

:::caution
The demo user `u` has no password and can use `sudo` without one. Do not expose the port to other computers.
:::

## Benchmarks

- `slip-host --stats` prints statistics every second. See [Find the bottleneck](/slipstream/host/performance/#find-the-bottleneck).
- `slip-probe` is a command-line client. It can request resolutions and frame rates, send input, and report received frames.
- `scripts/bench.sh` runs a set of benchmarks against the demo.

## Documentation

This site is in `docs/` and uses [Starlight](https://starlight.astro.build). It requires Node 24, or Node 22.23.4 or newer:

```bash
cd docs && npm install && npm run dev
```

`npm run build` also checks internal links.
