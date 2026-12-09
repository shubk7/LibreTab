# LibreTab Windows display driver

An Indirect Display Driver (IddCx, UMDF 2, C++) that publishes the tablet panel
as a real Windows monitor. The daemon creates the software device and keeps it
alive; the driver only does what Windows needs a driver for. All policy and
pixel handling stays in Rust.

## What it does today

- Publishes one virtual monitor, **edid-less** (ADR-0031). IddCx asks
  `EvtIddCxMonitorGetDefaultDescriptionModes` for the mode list, so no EDID is
  synthesized.
- Default mode list (`Modes.h`): `2000x1200@60` (preferred), `1920x1080@60`,
  `1024x768@60`.
- Accepts live mode-list updates through a versioned, administrator-only
  control IOCTL (`Control.h`). A target change inside the current description
  uses `IddCxMonitorUpdateModes`; a new mode grows the description and
  re-creates the monitor, because the OS lists only the intersection of the
  description and target modes (ADR-0032).
- Responds to mode commits with success and records the committed refresh rate,
  so the user can pick a mode in Windows settings and the host sees the real
  rate in the frame header.
- Consumes the swap chain (`SwapChainProcessor`): a worker thread creates a
  D3D11 device on the render adapter, acquires/finishes every presented frame,
  copies changed frames into a staging texture and publishes them through
  `FrameSink` (below). Idle re-presents and protected surfaces are skipped.
- Publishes frames through an administrator-only shared ring (`FrameSink`,
  `Control.h`, ADR-0033): `Global\LibreTabFrames.<generation>` holds a
  4096-byte header plus three seqlock slots of BGRA pixels, and
  `Global\LibreTabFramesReady.<generation>` is an auto-reset event. The Rust
  consumer (`crates/libretab-display/src/windows_frames.rs`) maps both, copies
  the newest complete slot and bumps a heartbeat so the driver only copies
  while a consumer is alive. A size change bumps the generation so a consumer
  can never read a differently sized ring; the consumer reloads geometry from
  `GET_FRAME_INFO`.

Not implemented yet:

- A signed driver and a production installer. The `.zip` bundle's `install.ps1`
  trusts the test certificate and registers the helper as a per-user logon task,
  but the driver is still test-signed and the archive is not attached to
  releases yet. `just vm-driver win11 installer` runs the bundle's own install
  and uninstall scripts in the VM and checks the result.

## Privileged host

`crates/libretab-display-host` is the elevated process that owns the device and
the ring (ADR-0034). `crates/libretab-display/src/windows_backend.rs` is the
daemon-side `DisplayBackend`; it connects to `\\.\pipe\LibreTabDisplayHost`,
applies modes, receives the ring as handles duplicated into its own process and
re-attaches after a generation change. `examples/display_client.rs` is a
standalone unprivileged capture client, and `just vm-driver win11 helper` runs
that path end to end.

## Layout

| File | Purpose |
|---|---|
| `Driver.cpp` | WDF/IddCx plumbing, adapter/monitor callbacks, mode list wiring |
| `Driver.h` | Contexts and WDF context accessors |
| `Control.h` | Local host/driver IOCTL ABI shared with `libretab-display` |
| `Modes.h` | Default mode list and signal-info helper |
| `FrameSink.cpp` | Shared-ring creation, seqlock publishing and heartbeat gating |
| `SwapChainProcessor.cpp` | Worker that consumes frames from the monitor's swap chain |
| `LibreTabIdd.inf` | UMDF/IddCx INF; hardware IDs `Root\LibreTabIdd` and `LibreTabIdd` |
| `LibreTabIdd.vcxproj` | WDK project: UMDF 2.25, IddCx 1.4, Spectre mitigation |

## Build

The driver requires Visual Studio Build Tools, the Windows SDK and the WDK
(26100 or newer); the software-device example uses the repo-pinned Rust MSVC
toolchain. The C++ project builds with `MSBuild`; it is not part of the Rust
workspace and `just ci` does not touch it (CI does type-check the Rust host for
the Windows target).

Inside the Windows dev VM the harness does everything:

```sh
just vm-toolchain win11     # once: VS Build Tools + SDK + WDK + pinned Rust
just vm-driver win11 build  # driver + Rust host; driver package in C:\libretab-driver\x64\Release\LibreTabIdd
```

## Install and test

```sh
just vm-driver win11 install  # build, test-sign, stage, bind to a test device
just vm-driver win11 check    # console-session probe: 2000x1200@60 is offered and accepted
just vm-driver win11 acl      # a limited token must be denied control access
just vm-driver win11 frames   # animate the desktop, assert frames and a live mode switch
just vm-driver win11 helper   # unprivileged client through the elevated helper, incl. re-attach
just vm-driver win11 ipc      # libretabd named-pipe status, duplicate bind and shutdown
just vm-driver win11 gui      # build and launch the dashboard (window and tray) against the daemon
just vm-driver win11 dist     # build the Windows .zip bundle and verify its contents
just vm-driver win11 installer # install the bundle, verify helper/device/doctor, then uninstall
```

To exercise a live mode change, pass the same list to the control client and
the probe:

```sh
LIBRETAB_CONTROL_MODES=1600x900@60,1280x720@50 \
LIBRETAB_CHECK_MODES=1600x900@60,1280x720@50 \
LIBRETAB_CHECK_TARGET=1600x900@60 \
just vm-driver win11 check
```

Use integer refresh rates in the expected list: Windows presents a 59.94 Hz
mode as both 59 and 60, as it does for a real monitor.

`install` runs `scripts/windows/install-driver.ps1`, which:

1. stops the previous Rust device host and removes any previous test device
   and every staged LibreTab package (`-ReplaceExisting`), so rebuilt
   executables and the bound DLL can be replaced without a reboot,
2. signs `LibreTabIdd.dll` with the self-signed `CN=LibreTab IddCx Test`
   certificate (machine store, trusted only in the throwaway VM),
3. regenerates and signs the catalog with Inf2Cat/signtool (signing the DLL
   invalidates the catalog),
4. stages the package with `pnputil /add-driver ... /install`.

`scripts/vm/driver.sh` then starts the production `IddCxDevice` wrapper through
`scripts/windows/start-device-host.ps1`. The `swdevice` example runs in an
elevated interactive scheduled task, creates `SWD\LibreTab\LibreTabIdd` with
hardware ID `Root\LibreTabIdd`, and keeps the handle open. PnP binds the staged
package automatically. Closing the process removes the monitor.

`frames` additionally starts `scripts/windows/animate-desktop.ps1` in the
console session to keep the desktop changing, then runs
`swdevice.exe --capture 5` over SSH. Capture also needs elevation because the
frame section allows SYSTEM and Administrators only. A static desktop produces
no new frames by design, so the stage fails if the animation is not visible.

`helper` is the same test through the production split (ADR-0034): the elevated
`libretab-display-host` owns the device and ring, and `display_client.exe` runs
from a `-RunLevel Limited` task. The client never touches the control interface
or the section by name; it asks the helper for the ring and maps the handles the
helper duplicated into its process. The stage checks 2000x1200, then keeps the
client running across a switch to 1920x1080 so the backend's generation
re-attach is exercised. It then runs `libretab doctor`, whose Windows checks
probe the helper's pipe and frame ring. The helper's log is
`C:\libretab-helper.log`.

`ipc` checks the daemon side of the same M3 work: it builds `libretabd` and
`libretab` without FFmpeg, starts the daemon from a limited console-session
task and talks to it over `\\.\pipe\LibreTabDaemon` from the SSH session. It
asserts `status`, rejects a second daemon and shuts the first one down. `gui`
builds `libretab-gui`, starts it in the console session against the fake
daemon and fails unless the process stays alive with a `LibreTab` window; it
then starts the dashboard with `--tray` and fails unless the notification-area
icon is created and the hidden window stays alive. `dist`
runs `scripts/windows/dist.ps1` (with `-NoFfmpeg`, because the VM has no FFmpeg
development headers), which test-signs the driver, stages the binaries and
scripts, writes `C:\libretab-dist\libretab-<version>-x86_64-pc-windows-msvc.zip`
and verifies the archive contents and the install/uninstall script syntax.

`SwDeviceCreate` requires administrator access, and the display probe needs
the interactive console session; SSH lands in session 0, which has no displays.
The VM autologons, so both the device host and the probe run from scheduled
tasks. The probe's output is read back from a file.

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

## Known install noise

`C:\Windows\INF\setupapi.dev.log` logs
`Using WDF schema version 2.23 when section requires version 2.25. Section = [LibreTabIdd_Install.NT.Wdf]`.
That is setupapi's schema choice for the section, not the UMDF library the
driver binds to: the installed
`HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\WUDF\Services\LibreTabIdd`
has `WdfMajorVersion=2`, `WdfMinorVersion=25` (from `UmdfLibraryVersion=2.25.0`),
the DLL is hardlinked into `%SystemRoot%\System32\drivers\UMDF` and the device
is `OK`. The line is a warning (`!`), not an error (B-042).
