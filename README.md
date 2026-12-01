# LibreTab

**Use your Android tablet as a companion device for your Windows or Linux PC. Free, open source, no ads, no trackers.**

> **Status: pre-alpha / design phase.** Nothing is usable yet. See [docs/ROADMAP.md](docs/ROADMAP.md) for where things stand.

Repository: https://github.com/shubk7/LibreTab

## What it will do

In priority order:

1. **Secondary display.** The tablet appears as a real monitor in your OS display settings. Resolution, refresh rate, mirror and extend are all handled by the OS, and every mode the tablet supports is offered.
2. **Touch and pen input.** Tablet touch and S Pen input reach the PC as native touch/pen input for that display, including pressure, tilt and buttons where supported.
3. **Camera, mic and speakers.** The tablet's camera, microphone and speakers show up as ordinary devices in any application.
4. **Drawing tablet.** Use the tablet as a pen tablet on its own, or alongside the display feature.
5. **Stream deck.** A fully customizable button panel, usable on its own or switchable from the display view.

**Release 1.0 covers features 1 to 3** on both Linux and Windows (milestones M1 to M6). Features 4 and 5 follow after 1.0.

Connections: ADB, Android Open Accessory (AOA), USB tethering and Wi-Fi, in that implementation order. USB is the primary transport and Wi-Fi is secondary. All connections are authenticated and encrypted using the Noise protocol after a one-time numeric-code pairing.

## Why another one?

Existing tools each fall short in some combination of: not open source, not free, no Linux support, limited features, no USB support, or ads and trackers. LibreTab aims to avoid all of these. See [docs/SCOPE.md](docs/SCOPE.md).

## Platforms

| | Host | Notes |
|---|---|---|
| Linux | Wayland only (KDE Plasma first) | X11 is not planned |
| Windows | Windows 11 | Unsigned/test-signed driver for now |
| Android | Tablet client (minSdk 30) | Developed against a Galaxy Tab S6 Lite |

Details in [docs/PLATFORMS.md](docs/PLATFORMS.md).

## Installing

Nothing to install yet. Planned distribution:

- **Linux:** a `.tar.gz` bundle now; AUR package, `.deb` and `.rpm` later.
- **Windows:** a `.zip` bundle now; an installer later.

## How it works (short version)

A Rust host daemon creates a virtual display (evdi on Linux, an IddCx driver on Windows), captures it, encodes it with hardware encoders, and sends it to the tablet over an encrypted, framed protocol. The tablet decodes it with `MediaCodec` and sends touch/pen input back. The dashboard (Slint) and the CLI are thin clients of the daemon. Full picture in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Building and contributing

```
git clone https://github.com/shubk7/LibreTab.git
cd LibreTab
just check-tools     # needs `just`; see docs/DEVELOPMENT.md
just ci
```

See [CONTRIBUTING.md](CONTRIBUTING.md) and [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md). Security issues: [SECURITY.md](SECURITY.md).

## Documentation

| Doc | Purpose |
|---|---|
| [SCOPE](docs/SCOPE.md) | Goals, non-goals, targets |
| [ARCHITECTURE](docs/ARCHITECTURE.md) | Components and data flow |
| [PROTOCOL](docs/PROTOCOL.md) | Wire protocol, pairing, security |
| [SECURITY](docs/SECURITY.md) | Threat model and protections ([reporting](../SECURITY.md)) |
| [PLATFORMS](docs/PLATFORMS.md) | Per-OS notes and packaging |
| [DEVELOPMENT](docs/DEVELOPMENT.md) | Setup, build, conventions, workflow |
| [TESTING](docs/TESTING.md) | Test tiers, simulated tablet, VM harness and setup runbook |
| [ROADMAP](docs/ROADMAP.md) | Milestones and known risks |
| [DECISIONS](docs/DECISIONS.md) | Architecture decision records |
| [BUGS](docs/BUGS.md) | Bug ledger: bugs encountered and fixes applied |

## License

GPL-3.0-only. See [LICENSE](LICENSE).
