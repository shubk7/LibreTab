# LibreTab Windows display driver

An Indirect Display Driver (IddCx, UMDF 2, C++) that publishes the tablet panel
as a real Windows monitor. The daemon creates the software device and keeps it
alive; the driver only does what Windows needs a driver for. All policy and
pixel handling stays in Rust.

## What it does today

- Publishes one virtual monitor, **edid-less** (ADR-0031). IddCx asks
  `EvtIddCxMonitorGetDefaultDescriptionModes` for the mode list, so no EDID is
  synthesized.
- Mode list (`Modes.h`, compiled in for now): `2000x1200@60` (preferred),
  `1920x1080@60`, `1024x768@60`.
- Responds to mode commits with success, so the user can pick a mode in Windows
  settings.
- Consumes the swap chain (`SwapChainProcessor`): a worker thread creates a
  D3D11 device on the render adapter and acquires/finishes every presented
  frame. The pixels are dropped; the monitor shows a black desktop.

Not implemented yet:

- Forwarding the acquired surface to the daemon (D3D11 shared texture plus a
  control channel).
- The daemon-to-driver control channel that will push the tablet's real mode
  list instead of the compiled-in one.

## Layout

| File | Purpose |
|---|---|
| `Driver.cpp` | WDF/IddCx plumbing, adapter/monitor callbacks, mode list wiring |
| `Driver.h` | Contexts and WDF context accessors |
| `Modes.h` | Compiled-in mode list and signal-info helper |
| `SwapChainProcessor.cpp` | Worker that consumes frames from the monitor's swap chain |
| `LibreTabIdd.inf` | UMDF/IddCx INF; hardware IDs `Root\LibreTabIdd` and `LibreTabIdd` |
| `LibreTabIdd.vcxproj` | WDK project: UMDF 2.25, IddCx 1.4, Spectre mitigation |

## Build

Requires Visual Studio Build Tools, the Windows SDK and the WDK (26100 or
newer). The project builds with `MSBuild`; it is not part of the Rust workspace
and `just ci` does not touch it.

Inside the Windows dev VM the harness does everything:

```sh
just vm-toolchain win11     # once: VS Build Tools + SDK + WDK
just vm-driver win11 build  # compile; package in C:\libretab-driver\x64\Release\LibreTabIdd
```

## Install and test

```sh
just vm-driver win11 install  # build, test-sign, stage, bind to a test device
just vm-driver win11 check    # console-session probe: 2000x1200@60 is offered and accepted
```

`install` runs `scripts/windows/install-driver.ps1`, which:

1. removes the previous test device and every staged LibreTab package
   (`-ReplaceExisting`), so a rebuilt DLL can replace the bound one without a
   reboot,
2. signs `LibreTabIdd.dll` with the self-signed `CN=LibreTab IddCx Test`
   certificate (machine store, trusted only in the throwaway VM),
3. regenerates and signs the catalog with Inf2Cat/signtool (signing the DLL
   invalidates the catalog),
4. stages the package with `pnputil /add-driver`,
5. creates a root-enumerated device with the WDK's `devgen`
   (`ROOT\DEVGEN\LIBRETABIDD`, hardware ID `Root\LibreTabIdd`) — this stands in
   for the daemon's `SwDeviceCreate` until that path exists,
6. runs `pnputil /add-driver ... /install`, which must come **after** the
   device exists: `pnputil` only binds to devices that are already present.

The display probe needs the interactive console session; SSH lands in session 0,
which has no displays. The VM autologons, so `scripts/vm/driver.sh` runs the
probe from an interactive scheduled task and reads its output file.

Test signing must be on in the guest (`bcdedit /set testsigning on`, reboot).
Nothing here is suitable for a normal user's machine yet; see "Signing" in
`docs/PLATFORMS.md`.

## Licensing

GPLv3, like the rest of LibreTab. Only the publicly documented WDK headers and
IddCx interfaces are used. Microsoft's IddSampleDriver (MS-PL) was consulted
inside the VM for the S4 spike only; none of its code is copied or translated
into this tree (ADR-0031).

## Known build noise

`InfVerif` logs `Unable to load DLL 'x86\InfVerif.dll'` because WDK 26100 ships
only the x64/arm64 verifier. The step is non-fatal and MSBuild still exits 0
(B-041).
