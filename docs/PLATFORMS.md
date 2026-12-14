# Platforms

Per-OS implementation notes. Items marked **(verify)** need a spike before being relied on.

## Linux (Wayland only; KDE Plasma first)

### Virtual display: evdi
- evdi is an out-of-tree kernel module (DKMS) with a userspace library (`libevdi`). It creates a virtual DRM connector that the compositor treats as another display.
- A custom **EDID** carries the tablet's mode list, which is how every supported resolution and refresh rate shows up in KDE's display settings. Verified in spike S1: KWin lists `2000x1200@60`, `1920x1080@60` and `1280x800@60` and picks the preferred mode.
- Frames come from system memory: the compositor renders, then copies into evdi's buffers. Use evdi's dirty rectangles to skip encoding unchanged frames. In S1 every update was a full frame, and the copy cost ~3.3 ms/frame at 2000x1200 (~15% of one core at 50 fps).
- **KWin 6.7+ composites evdi outputs in software unless patched.** evdi is a platform DRM device with no render node, so KWin pairs it with its udmabuf/llvmpipe software render device. That added ~17% of one core at 2000x1200 in S1. KWin 6.7.0 crashed on this path (KDE bug 521668); 6.8.3 is stable. A small KWin patch in `packaging/kwin/` pairs display-only platform devices with the internal GPU instead (ADR-0030, `just kwin-patch`); Mutter and wlroots already do this. LibreTab does not add a compositor-specific backend.
- The client must keep an `evdi_request_update` outstanding and ask for the next update right after each grab. Otherwise KWin reports pageflip timeouts and no frames arrive (found the hard way in S1).
- Creating a node at runtime needs root: `/sys/devices/evdi/add` is `0600 root:root`. Nodes pre-created with `initial_device_count` are usable by the seat user because systemd-logind grants an ACL on `/dev/dri/cardN`. M2 must decide between a modprobe option, a udev rule and a privileged helper (R-013).
- Keep evdi behind `DisplayBackend` for testability and for the Windows backend; a compositor-native backend is not a Linux fallback.
- Licensing: `libevdi` is LGPL, compatible with GPLv3. Check the kernel module's license before shipping anything that bundles it.
- Building evdi against a clang-built kernel (CachyOS): `make LLVM=1 CC=clang FLAGS_C="-Wall -Wextra -Wno-error=missing-field-initializers -Wno-unused-parameter" module library`. The stock flags include the GCC-only `-Werror=discarded-qualifiers`.

### Input: uinput
`crates/libretab-input` implements this; `docs/DECISIONS.md` ADR-0036 records why.
- Two virtual devices through `/dev/uinput`, not one: libinput classifies a device by its capabilities, and a device that can do both is treated as a tablet whose finger contacts are dropped. `LibreTab pen` carries `ABS_X/Y`, `ABS_PRESSURE`, `ABS_TILT_X/Y`, `ABS_DISTANCE`, `BTN_TOOL_PEN`, `BTN_TOOL_RUBBER`, `BTN_TOUCH`, `BTN_STYLUS`, `BTN_STYLUS2`; `LibreTab touchscreen` uses multitouch protocol B (`ABS_MT_SLOT`, `ABS_MT_TRACKING_ID`, `ABS_MT_POSITION_X/Y`, `ABS_MT_PRESSURE`, `ABS_MT_TOUCH_MAJOR`).
- `ABS_X`/`ABS_Y` need a resolution (100 units/mm) or libinput ignores the device with "missing tablet capabilities: resolution" (S11).
- KWin binds every tablet and touchscreen to a single output, so an absolute device cannot span the desktop: a tablet tool follows the *active* output until its device is assigned, and a touchscreen falls back to the internal panel by UUID, name, physical size or internal-output heuristics (`MapToWorkspace` defaults to false; B-066). The daemon therefore assigns both devices to the virtual output through the writable `org.kde.KWin.InputDevice.outputName` property on `/org/kde/KWin/InputDevice/<sysname>` — the switch the Input Devices KCM uses — looking them up by name, vendor and product over `busctl --user`. The assignment applies immediately and KWin persists the output UUID in `kcminputrc`. Tablet coordinates then pass through unchanged and the compositor scales them onto that output.
- `kscreen-doctor --json` is still read (every 30 s, retried every 2 s while the output has no layout entry) to know whether the output is enabled: contacts are dropped rather than injected while it is missing, so they never land on the laptop panel. The same refresh re-asserts the assignment, because a recreated evdi output gets a new UUID and loses it. This work runs on a dedicated mapping worker; it queries a cloned layout without holding the mapping lock, so motion events only read the cached result and never wait for `kscreen-doctor` or `busctl` (B-071). Do not use KWin's `supportInformation` for geometry: on KWin 6.8.3 it prints the primary output's `Geometry` and `Scale` for every screen (B-065). Writing `kcminputrc` from another process does not work — KWin caches it and reads it only when it adds a device, and neither `KGlobalSettings.notifyChange` nor `org.kde.KWin.reconfigure` applies a runtime edit (measured).
- Permissions: `/dev/uinput` is root-only on a stock system. The bundle ships `packaging/linux/60-libretab.rules`, which tags the node `uaccess` so logind grants the seat user an ACL; a system-wide `install.sh --prefix /usr/local` installs it, a per-user install prints the command. `libretab doctor` warns when the node is not writable and when `kscreen-doctor`/`busctl` are missing or KWin does not answer on the session bus. Don't run the daemon as root.

### Camera and audio
- Camera: `v4l2loopback` (another DKMS module). Many apps (browsers, OBS, conferencing) still rely on V4L2, so PipeWire alone is not enough yet. Use `exclusive_caps=1` and a stable device label.
- Audio: PipeWire virtual source (tablet mic) and virtual sink (tablet speakers) with proper names/icons so they look like normal devices.

### Tray and UI
- Slint for the dashboard. Tray via StatusNotifierItem (`ksni`), with an in-memory icon so it works before installation. KDE shows it natively; stock GNOME does not show tray icons without an extension, so the dashboard remains fully usable without a tray (if the watcher is missing, `--tray` falls back to a visible window).

### Packaging and shipping
- **Now: a `.tar.gz` bundle** produced by `just dist` (`scripts/dist.sh`), built and smoke-tested by CI. Contents today: `libretabd`, `libretab` (including `settings`), `libretab-gui` (the Slint dashboard with a streaming-settings panel), a systemd user unit that runs `libretabd --display evdi`, a desktop entry and icon the installer points at the chosen prefix, `install.sh`/`uninstall.sh` that copy files under a prefix (default `~/.local`, or `/usr/local` with sudo) without touching the trust store, a short README and the LICENSE. Runtime settings live in `config.toml` in the daemon data directory (ADR-0025), which the bundle never ships or overwrites. The udev rules join with the input milestone (M4); the Windows `.zip` is still to come (M3). Tags run `.github/workflows/release.yml`, which rebuilds the bundle, checks the tag against the workspace version and attaches the archive to the GitHub release.
- The bundle does **not** include evdi, v4l2loopback or KWin. v4l2loopback comes from the distribution (DKMS); evdi must be the patched build from `packaging/evdi/` (ADR-0027); KWin should be the patched build from `packaging/kwin/` (ADR-0030). `libretab doctor` checks modules, permissions, compositor and GPU and says exactly what is missing; it cannot tell a patched from a stock KWin.
- **Later:** AUR package (first, since the dev machine is CachyOS), then `.deb` and `.rpm`.
- Kernel modules and udev rules rule out Flatpak.
- **Secure Boot:** DKMS modules must be signed or the user must enroll a key. Document this in the install guide.

## Windows (Windows 11)

### Virtual display: IddCx
- An Indirect Display Driver (UMDF 2) written in **C++**, at `driver/windows/`. Rust driver tooling does not, as far as we know, offer mature IddCx support. Re-check before each major driver change.
- The driver only creates monitors, publishes modes and hands swap-chain frames to the host. Everything else is in the Rust host.
- Frames cross the UMDF/process boundary through a named shared section and event, not a shared D3D11 texture: the worker copies each changed frame into `Global\LibreTabFrames.<generation>` (a 4096-byte header plus three seqlock slots) and signals an auto-reset event, and the Rust consumer copies the newest complete slot (ADR-0033). The section is administrator-only, the same boundary as the control interface. A static desktop re-presents the same frame, so the driver only publishes when the picture changed and the host repeats the last frame; a stopped consumer stops the copy after two seconds without a heartbeat. A size change creates a new generation and the consumer reattaches through `GET_FRAME_INFO`.
- The first monitor is **edid-less** (ADR-0031). IddCx's `EvtIddCxMonitorGetDefaultDescriptionModes` supplies the mode list, so the driver does not build an EDID and the OS does not need a descriptor parser. The list starts from the compiled-in defaults (`Modes.h`) and the daemon can replace it at runtime through a versioned, administrator-only control IOCTL (`Control.h`). Because the OS lists the intersection of the monitor description and target modes, a live update that adds a mode re-creates the monitor (ADR-0032).
- Root-enumerated: `IddCxDevice` (`libretab-display`) calls `SwDeviceCreate` with hardware ID `Root\LibreTabIdd` and keeps the handle for the life of the session, so the monitor appears and disappears with the host. PnP assigns `SWD\LibreTab\LibreTabIdd`; the VM harness runs the same wrapper through `examples/swdevice.rs` (`just vm-driver`). Closing the handle removes the monitor (S5).
- **Administrator access is required for `SwDeviceCreate`.** A limited token gets `E_ACCESSDENIED`, so a small elevated per-session display helper (`libretab-display-host`) owns the software device, the mode IOCTL and the frame ring; the dashboard and daemon stay unprivileged and receive duplicated frame-section/event handles over a local pipe (ADR-0034, S9). The pipe's DACL admits SYSTEM, Administrators and the logged-on user; `ATTACH` re-checks the target PID's user and session before opening an administrator-only ring object. The pipe and those target-PID checks are the security boundary to keep minimal.
- Written from scratch against the public WDK headers. Microsoft's MS-PL IddSampleDriver was consulted only as a transient reference inside the VM; no code is copied into the GPLv3 tree.
- Test in a VM first, with test signing enabled. `just vm-driver win11 check` builds, installs and verifies that the monitor offers and accepts 2000x1200@60, including live mode-list changes when `LIBRETAB_CONTROL_MODES` is set. `just vm-driver win11 acl` verifies that a limited token is denied. `just vm-driver win11 frames` animates the console desktop and fails unless the Rust host receives the expected number of frames with changing content, then repeats after a live switch to 1920x1080@60. `just vm-driver win11 helper` runs the same check through the privileged helper with an unprivileged client, including re-attaching after that live switch. `libretab doctor` uses the same helper protocol: it reports the helper and the current frame ring, or fails with the fix when the helper is missing. Windows reports a 59.94 Hz mode as both 59 and 60, matching a real monitor; automated expectations should use integer rates or accept both.

### Local IPC
- The daemon and its CLI/dashboard share the versioned postcard envelopes from `libretab-core::ipc` over `\\.\pipe\LibreTabDaemon` (ADR-0023). The pipe DACL admits SYSTEM, Administrators and the logged-on user, so another user cannot impersonate the daemon or inject requests; `PIPE_REJECT_REMOTE_CLIENTS` rejects SMB clients, and `FILE_FLAG_FIRST_PIPE_INSTANCE` turns a second bind into "already running".
- Named pipes live in a machine-wide namespace, so the fixed name allows one daemon per machine, not one per user; that matches the interactive single-user design, but fast user switching between two accounts that both run LibreTab needs a per-user name. The daemon must stay in the user session (ADR-0008), never a Windows service.
- `just vm-driver win11 ipc` builds `libretabd`/`libretab` without FFmpeg, starts the daemon from a console-session task and checks `status`, duplicate-bind rejection and `shutdown` from the SSH session (session 0), which also proves the DACL admits the same user across sessions.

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
- Same Slint dashboard, built and launched by `just vm-driver win11 gui` in the VM. It connects to `libretabd` over the named pipe and adds a notification-area icon (`tray-icon`) driven from the same UI thread: `--tray` starts hidden and closing the window hides it. Windows defaults to Slint's software renderer because VMs and RDP sessions often lack an OpenGL 2.0 driver; `SLINT_BACKEND=winit-femtovg` selects the GPU renderer.

### Packaging and shipping
- **Now: a `.zip` bundle** produced by `just dist-windows` (Windows only; `scripts/windows/dist.ps1` uses the WDK toolchain) and attached to GitHub releases. Contents: `bin/libretabd.exe`, `bin/libretab.exe`, `bin/libretab-gui.exe`, `bin/libretab-display-host.exe`, the test-signed driver package (`LibreTabIdd.dll`/`.inf`/`.cat` plus the test certificate), `install.ps1` / `uninstall.ps1`, and a short README. `install.ps1` copies the binaries to `C:\Program Files\LibreTab`, registers the helper as a per-user logon task with the highest privileges, and (with `-TrustTestCertificate`) trusts the development certificate and stages the driver. It refuses the driver unless test signing is enabled and the switch is given, and needs an elevated prompt; the scripts say so plainly. `just vm-driver win11 installer` runs the bundle's install and uninstall scripts in a clean VM, checks the installed files, helper task, device and `doctor`, and requires the uninstall to remove them.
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
