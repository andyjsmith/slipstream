---
title: Building from source
description: Building the host, the viewer, the library and the packages, trying them on one PC, and measuring speed.
---

Everything is in [one repository](https://github.com/andyjsmith/slipstream). Most of it is Rust, and most builds run in containers that have what they need.

## Linux

With Docker:

```bash
scripts/dev.sh cargo build --release
```

The first run needs the image `slip-dev`, which `scripts/demo.sh start` makes. To build without a container, install the packages that `docker/dev.Dockerfile` lists.

## Windows

`scripts/windows.sh` cross-compiles from Linux or WSL with Docker, and puts the result into `dist/`:

```bash
scripts/windows.sh host
```

`viewer` and `capi` (the library) work the same way. The display driver needs Windows with Visual Studio's C++ tools:

```powershell
driver\build.ps1 -Out dist\display
```

## Packages

| Command | Makes |
| --- | --- |
| `packaging/linux.sh deb`, `packaging/linux.sh rpm` | Host packages, and the one for Proxmox |
| `packaging/appimage.sh` | The viewer for Linux |
| `packaging/mac.sh` | The viewer for macOS |
| `packaging/windows.sh` | Both Windows installers, with NSIS |
| `packaging/library.sh` | The archives of the library |

They expect the tools and paths that `.github/workflows/ci.yml` sets up, so look there first. The workflow builds all of them for each change. A tag `v…` that matches the version in `Cargo.toml` makes a release.

## Tests

```bash
scripts/dev.sh cargo test --workspace
```

Some need a desktop, and skip themselves if there is none.

## Trying it on one PC

On Windows with WSL and Docker, a Plasma desktop runs in a container and the viewer on Windows shows it:

```bash
scripts/demo.sh start
```

```bash
scripts/demo.sh view
```

```bash
scripts/demo.sh stop
```

- `view` needs Rust for Windows, to build the viewer once.
- The desktop's user `u` has no password, and `sudo` works without one. Do not open the port to others.
- `SLIP_CPUS=0-3 scripts/demo.sh start` limits the desktop to four CPUs, like a small virtual machine.

## Measuring

- `slip-host --stats` prints a line for each second. [What it means](/slipstream/host/performance/#what-limits-the-speed).
- `slip-probe` is a client without a window. It connects, asks for sizes and frame rates, types, and reports what arrives.
- `scripts/bench.sh` runs one after the other against the demo.

## This site

It is in `docs/`, made with [Starlight](https://starlight.astro.build). With Node 24, or 22.23.4 and newer:

```bash
cd docs && npm install && npm run dev
```

`npm run build` also checks all links between pages.
