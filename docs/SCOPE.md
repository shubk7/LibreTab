# Scope

## Vision

A free, open source, high-quality way to use an Android tablet as a companion for a Windows or Linux PC, with no ads, no trackers and no paywalls.

## Why this exists

Existing tools each fall short in some combination of: closed source, paid, no Linux support, limited features, no USB support, ads/trackers. LibreTab exists to avoid every one of these.

## Features and priority

Implementation order matches priority (1 = highest).

| # | Feature | Summary | Release |
|---|---|---|---|
| 1 | Secondary display | Appears as a real monitor. The OS controls resolution, refresh, mirror/extend. All tablet-supported modes are offered in OS settings (hard requirement). | 1.0 |
| 2 | Touch / pen input | Delivered to the OS as native touch/pen input for that display. Pressure, tilt and buttons where available. | 1.0 |
| 3 | Camera / mic / speakers | Selectable as normal devices in any app. | 1.0 |
| 4 | Drawing tablet | Standalone mode (like a pen tablet) or combined with feature 1. User's choice. | after 1.0 |
| 5 | Stream deck | Fully customizable. Standalone, or switchable from the display view with a quick button. | after 1.0 |

## Release 1.0

Release 1.0 is reached when milestone **M6** of [ROADMAP.md](ROADMAP.md) is complete (ADR-0015): display on Linux and Windows, the dashboard, input, all four transports (ADB, AOA, USB tethering, Wi-Fi), and camera/mic/speakers. Drawing tablet mode and the stream deck follow in later releases.

## Connectivity

- Transports, in implementation order: **ADB, AOA, USB tethering, Wi-Fi**.
- USB is primary, Wi-Fi secondary.
- One transport abstraction, one framing protocol (see PROTOCOL.md).
- One-time pairing with the Noise protocol, verified with a numeric code (Bluetooth-style). Applies to USB too.

## Platforms

- **Host:** Linux (Wayland only; KDE Plasma first), **Windows 11 only** (ADR-0014).
- **Client:** Android, minSdk 30.
- Single developer initially; maintainers may join after the first release.

## Distribution

- **Linux:** `.tar.gz` bundle now. AUR package, `.deb` and `.rpm` later.
- **Windows:** `.zip` bundle now. Installer later.
- Bundles are attached to GitHub releases (ADR-0016).

## Targets

| Metric | Target |
|---|---|
| Glass-to-glass latency, USB, 60 Hz | p50 <= 40 ms, p95 <= 60 ms (stretch: 30 ms) |
| Glass-to-glass latency, Wi-Fi | p50 <= 70 ms |
| Host CPU, connected with a static screen | Near zero (skip encoding when nothing changed) |
| Connect time (USB, already paired) | A few seconds from plug-in to picture |

Targets are measured on real hardware (see TESTING.md), never in VMs. The Galaxy Tab S6 Lite is, as far as we know, a 60 Hz device, so high-refresh behavior needs a second test device.

## Principles

- **Quality, performance, consistency** over breadth. Same UX on Windows and Linux.
- Use standard OS mechanisms (virtual displays, input injection, virtual devices) and hide the seams so it feels like one product.
- **Privacy:** no telemetry, no analytics, no ads, no third-party network calls. Ever.
- **Secure by default:** nothing connects without pairing. No unauthenticated mode.
- Latency beats completeness: drop frames rather than queue them.
- Reproducible: a fresh clone plus the documented setup builds and tests.

## Non-goals (for now)

- X11 on Linux.
- Windows 10 and earlier.
- macOS, iOS or ChromeOS hosts or clients.
- Remote access over the internet (Wi-Fi means the local network).
- Cloud accounts, sync or any server-side component.

## Open questions

- Windows driver signing path for a public release (R-003 in ROADMAP.md).
- Whether the 1.0 scope is realistic for one maintainer (R-012); revisit after M3.
