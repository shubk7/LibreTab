# LibreTab for Windows

This bundle contains the host side of LibreTab:

| Path | What |
|---|---|
| `bin/libretabd.exe` | the daemon: virtual display, encoder, encryption, pairing store |
| `bin/libretab.exe` | the CLI: `status`, `devices`, `pair`, `connect`, `disconnect`, `settings`, `doctor` |
| `bin/libretab-gui.exe` | the dashboard: devices, pairing, live status |
| `bin/libretab-display-host.exe` | the privileged display helper (starts at logon) |
| `driver/LibreTabIdd.*` | the test-signed IddCx driver package and its certificate |
| `install.ps1`, `uninstall.ps1` | install or remove everything above |

## Test signing

**This build is test-signed, not production-signed.** Windows only loads the
driver when test signing is enabled:

```powershell
bcdedit /set testsigning on
```

Reboot after changing it. `install.ps1` warns when test signing is off and
trusts the bundled `LibreTab IddCx Test` certificate (development only).

## Install

Extract the whole `.zip`, then run from an **elevated** PowerShell prompt:

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1 -TrustTestCertificate
```

It copies the binaries to `C:\Program Files\LibreTab`, trusts the bundled
development certificate, stages the driver, and registers
`libretab-display-host.exe` as a per-user logon task with the highest
privileges. Task Scheduler starts it in every session; there is no UAC prompt.
Only the helper runs elevated.

The driver install refuses to proceed unless test signing is enabled and the
new `-TrustTestCertificate` switch is given; trusting a self-signed root is a
deliberate, clearly labelled action for a development build.

Options: `-InstallDir DIR` installs elsewhere, `-NoDriver` skips the driver
(for a machine where it is already staged), `-NoStart` does not start the
helper after registering it.

## Run

The daemon and dashboard run in your user session, not elevated:

```powershell
& "C:\Program Files\LibreTab\libretabd.exe" --display iddcx   # terminal 1
& "C:\Program Files\LibreTab\libretab-gui.exe"                 # terminal 2
```

`libretab pair` prints a six-digit code for the tablet; the dashboard shows
the same prompt. `libretab status` reports the session and pipeline counters.
Logs go to stderr; set `RUST_LOG` for more detail (never contains keys or
pairing codes). Settings and the trust store live in
`%LOCALAPPDATA%\LibreTab` (override with `--data-dir`).

The dashboard adds a notification-area icon; `--tray` starts hidden and closing
the window hides it, and Quit in the tray exits.

## Limitations

This is an M3 development bundle. The driver is test-signed. A signed driver
and a real installer (MSI or Inno Setup) come later; see `docs/ROADMAP.md`.

## FFmpeg in this bundle

If `bin\` also contains `avcodec-*.dll` and the other FFmpeg DLLs, this bundle
was built with the H.264 encoder. Those DLLs come from the FFmpeg build the
packager used (FFmpeg is GPLv3, like LibreTab). Publishing such a bundle means
redistributing FFmpeg, so the corresponding sources and build scripts must be
offered alongside it; see https://ffmpeg.org/legal.html. Bundles built with
`-NoFfmpeg` (the VM `dist` stage and other packaging-only builds) have no
encoder and cannot stream.

## Uninstall

From an elevated PowerShell prompt:

```powershell
powershell -ExecutionPolicy Bypass -File .\uninstall.ps1
```

It stops the helper, removes the virtual display device and staged driver,
removes the test certificate, and deletes `C:\Program Files\LibreTab`. The
trust store and pairings in `%LOCALAPPDATA%\LibreTab` are kept; delete that
directory yourself to forget every paired tablet.
