# Platforms

Per-OS implementation notes. Items marked **(verify)** need a spike before being relied on.

## Linux (Wayland only; KDE Plasma first)

### Virtual display: evdi
- evdi is an out-of-tree kernel module (DKMS) with a userspace library (`libevdi`). It creates a virtual DRM connector that the compositor treats as another display.
- A custom **EDID** carries the tablet's mode list, which is how every supported resolution and refresh rate shows up in KDE's display settings.
- Frames come from system memory: the compositor renders on its GPU, then copies into evdi's buffers. This is fine at 1080p60 and gets costly at high resolution and refresh. Use evdi's dirty rectangles to skip encoding unchanged frames.
- Hybrid graphics (Intel iGPU + Nvidia dGPU) is the main known risk. **Spike S1 must run on the actual dev laptop.**
- Keep evdi behind `DisplayBackend` so a compositor-native backend (KWin virtual outputs, Mutter virtual monitors) can be added if evdi's performance or stability is not good enough.
- Licensing: `libevdi` is LGPL, compatible with GPLv3. Check the kernel module's license before shipping anything that bundles it.

### Input: uinput
- Create virtual devices through `/dev/uinput`: a touchscreen device and a tablet (pen) device. Pen axes: `ABS_X/Y`, `ABS_PRESSURE`, `ABS_TILT_X/Y`, `ABS_DISTANCE`, plus `BTN_TOOL_PEN`, `BTN_TOUCH`, `BTN_STYLUS`, `BTN_STYLUS2`.
- Mapping a device to a specific output is compositor-specific. KWin supports per-device output mapping through its input device settings (D-Bus). **(verify the exact mechanism in spike S6.)**
- Permissions: a udev rule or uaccess ACL for `/dev/uinput`, installed by the package. Don't ask users to run the daemon as root.

### Camera and audio
- Camera: `v4l2loopback` (another DKMS module). Many apps (browsers, OBS, conferencing) still rely on V4L2, so PipeWire alone is not enough yet. Use `exclusive_caps=1` and a stable device label.
- Audio: PipeWire virtual source (tablet mic) and virtual sink (tablet speakers) with proper names/icons so they look like normal devices.

### Tray and UI
- Slint for the dashboard. Tray via StatusNotifierItem (`ksni` or similar). KDE supports this natively. Stock GNOME does not show tray icons without an extension, so the dashboard must remain fully usable without a tray.

### Packaging and shipping
- **Now: a `.tar.gz` bundle** produced by `just dist` and attached to GitHub releases. Contents: `libretabd`, `libretab`, `libretab-gui`, udev rules, a desktop entry, an autostart/systemd user unit, an `install.sh`/`uninstall.sh` that copy files under a prefix (default `~/.local`, or `/usr/local` with sudo), and a short README.
- The bundle does **not** include evdi or v4l2loopback. Users install those from their distribution (DKMS). `libretab doctor` checks modules, permissions, compositor and GPU and says exactly what is missing.
- **Later:** AUR package (first, since the dev machine is CachyOS), then `.deb` and `.rpm`.
- Kernel modules and udev rules rule out Flatpak.
- **Secure Boot:** DKMS modules must be signed or the user must enroll a key. Document this in the install guide.

## Windows (Windows 11)

### Virtual display: IddCx
- An Indirect Display Driver (UMDF 2) written in **C++**. Rust driver tooling does not, as far as we know, offer mature IddCx support. Re-check before each major driver change.
- The driver only: creates monitors, publishes EDID modes, and hands swap-chain frames to the host (shared D3D11 textures + IOCTLs). Everything else is in the Rust host.
- Evaluate permissively licensed existing IDD projects and Microsoft's sample as a starting point, after checking their licenses.
- Test in a VM first, with test signing enabled.

### Signing (open problem)
- For now users install an unsigned/test-signed driver, which requires test-signing mode and Secure Boot off. That excludes many users and some games with anti-cheat.
- A signed release needs Microsoft attestation signing through the Hardware Dev Center, which requires an EV code-signing certificate. Decide funding/sponsorship before a public release. Tracked as R-003 in ROADMAP.md.

### Input: Pointer Injection API
- `CreateSyntheticPointerDevice` and `InjectSyntheticPointerInput`, using `PT_TOUCH` for touch and `PT_PEN` for pen (pressure, tilt, rotation, barrel/eraser flags, hover). Coordinates are in virtual-desktop space, which makes mapping to the tablet's monitor straightforward.
- Needs the interactive user session, so the daemon is not a Windows service.

### Camera and audio
- Camera: Media Foundation virtual camera (`MFCreateVirtualCamera`), available on Windows 11 only.
- Audio: a virtual audio driver. Microsoft's SYSVAD sample is a possible base **(verify license and effort)**.
- Both are later-stage work; features 1 and 2 come first.

### Tray and UI
- Same Slint dashboard. Tray via the Windows notification area API (`tray-icon` or similar).

### Packaging and shipping
- **Now: a `.zip` bundle** produced by `just dist` (PowerShell script under `scripts/windows/`) and attached to GitHub releases. Contents: `libretabd.exe`, `libretab.exe`, `libretab-gui.exe`, the driver package files, `install-driver.ps1` / `uninstall-driver.ps1` (they require test-signing mode for now and explain that clearly), and a short README.
- **Later:** a proper installer (MSI/WiX or Inno Setup; decide in an ADR), ideally with a signed driver (see Signing).

## Android (tablet client)

- minSdk 30 (`MediaCodec` `KEY_LOW_LATENCY`), targetSdk the current stable level.
- Compose for settings and the stream deck editor. Video through `SurfaceView` + `MediaCodec`, not Compose.
- Dedicated thread for receive to decode. Use `requestUnbufferedDispatch` and batched/historical `MotionEvent` data for pen/touch (verify benefit in spike S6).
- Camera and microphone capture need foreground services with the correct service types on recent Android versions.
- AOA: the app declares an accessory filter so plugging into the PC launches it. Details in the transport spike.
- Codec support differs per device. Query `MediaCodecList` at runtime and report in capabilities; don't hardcode.
- Reference device: Samsung Galaxy Tab S6 Lite with S Pen. A second device with a high-refresh display is needed to validate refresh behavior beyond 60 Hz.

## Consistency checklist (both hosts)

- Same pairing flow and wording.
- Same device and mode names in the UI.
- Same CLI commands and output.
- Same error messages for the same problems, with actionable text.
