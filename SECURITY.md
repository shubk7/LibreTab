# Security Policy

## Status

LibreTab is pre-alpha and has had no security audit. Do not rely on it to protect sensitive data yet.

## Reporting a vulnerability

Please report privately, not through public issues.

- Preferred: GitHub private vulnerability reporting: https://github.com/shubk7/LibreTab/security/advisories/new
- Alternative: email shubhamvinayakkulkarni@gmail.com

Include what you found, how to reproduce it, the affected version/commit and platform, and the impact you see. We aim to acknowledge reports within a few days and to agree on a disclosure timeline with you. Please give us reasonable time to fix before disclosing.

## Supported versions

Pre-1.0: only the latest commit on `main` and the latest release.

## Scope

In scope: the host daemon, CLI, GUI, Android app, shared protocol crate, Windows driver, installers/packages, and the pairing and transport protocol.

Out of scope: vulnerabilities in the OS, compositors, drivers or libraries we depend on (report those upstream; tell us if we must mitigate), and attacks requiring an already fully compromised host or tablet.

## Security design summary

- **Authenticated, encrypted transport always,** including over USB. Noise protocol (`snow`); see [docs/PROTOCOL.md](docs/PROTOCOL.md).
- **Pairing:** first connection uses Noise XX with a 6-digit numeric comparison shown on both devices, plus an explicit "trust this device" prompt. Reconnects use IK with fallback to pairing; a changed key is never silently trusted.
- **No unauthenticated mode.**
- **Peer data is untrusted:** lengths are bounded, frame sizes capped, the framing parser is fuzzed.
- **Least privilege:** the daemon does not run as root. Linux needs only device access for uinput/evdi through udev rules. The Windows driver is minimal.
- **Privacy:** no telemetry, analytics or third-party network calls. Logs never contain keys or pairing codes.

## Known limitations (pre-1.0)

- The Windows driver is unsigned or test-signed, which requires lowering a Windows security setting. Users should only do this on machines they understand and control.
- Kernel modules on Linux (evdi, v4l2loopback) run with kernel privileges. They are third-party code that we depend on.
- The 6-digit pairing code gives limited entropy and relies on rate limiting and the user actually comparing the codes.
- Once a device is paired, a compromised paired device can inject input into the host. Unpair devices you no longer trust.

## Hardening checklist (maintainers)

- [ ] Enable GitHub private vulnerability reporting in the repository settings
- [ ] Fuzz the framing and control-message parsers
- [ ] Threat model document (in `docs/` once the protocol stabilizes)
- [ ] Reproducible, signed releases
- [ ] Dependency audit in CI (`cargo deny`, `cargo audit`)
- [ ] Key storage review per platform
