# KWin patch: render display-only platform outputs on a GPU

LibreTab's evdi output is a `DRM_BUS_PLATFORM` DRM device with a primary node
but no render node. KWin 6.7+ pairs display devices with render devices in
`GpuManager::findCompatibleRenderDevice()`. For platform display devices it
only considers render devices on the platform bus. On an x86 hybrid laptop the
GPUs are on the PCI bus, so no hardware candidate exists and KWin falls back to
its udmabuf/llvmpipe software device. The compositor then renders the tablet
output on the CPU (~17% of one core at 2000x1200 in S1).

`0001-render-platform-display-devices-on-a-gpu.patch` lets a display-only
platform device (no `DRM_NODE_RENDER`) pair with any render device, and prefers
the internal GPU when several are available. That is normally the GPU KWin
already uses as its primary device, so evdi is rendered on the GPU and copied
to evdi's system-memory buffer.

The evdi pageflip patch (ADR-0027) and this patch are independent: one changes
when evdi reports the flip, the other changes which device KWin renders with.
Mutter and wlroots/Aquamarine already render on the primary GPU and copy to the
virtual output, so this patch is only for KWin.

## Status

Vendored because KWin v6.8.3 and master (2026-12-06) do not have the fix.
The patch is deliberately small and stays inside `GpuManager`; it does not add
a compositor-specific backend to LibreTab. Rebase it when KWin changes the
render-device selection code. See spike S7 (`spikes/s7-kwin-evdi-gpu/`) and
ADR-0030.

## Build

The patch is against KWin v6.8.3. Install the distribution's KWin build
dependencies (`cmake`, `ninja`, Qt 6, KF6, `extra-cmake-modules`,
`plasma-wayland-protocols`, `wayland-protocols`, Mesa/EGL, libdrm, libinput,
Wayland), then:

```sh
git clone --depth 1 --branch v6.8.3 https://invent.kde.org/plasma/kwin.git /tmp/kwin
cd /tmp/kwin
patch -p1 < /path/to/packaging/kwin/0001-render-platform-display-devices-on-a-gpu.patch
cmake -B build -G Ninja -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX=/usr -DBUILD_TESTING=OFF
cmake --build build
```

To try it without replacing the system package, install into a private prefix
and run that binary instead of `/usr/bin/kwin_wayland`:

```sh
cmake -B build -G Ninja -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="$HOME/.local/kwin-patched" -DBUILD_TESTING=OFF
cmake --build build
cmake --install build
```

The session's systemd unit starts `/usr/bin/kwin_wayland`. Either install the
patched binary system-wide, or point a user unit override at the private copy.
Do not run two KWin instances on the same DRM devices.

## Verify

With evdi loaded, KWin should no longer log

```
Couldn't find any render device for /dev/dri/cardN
```

for the evdi card, and `journalctl` with `QT_LOGGING_RULES` set to
`kwin_core.debug=true;kwin_drm.debug=true` should show the evdi output paired
with the hardware GPU. Measure with `just evdi-rate` and a real session
(`docs/bench/2026-12-03-evdi-capture-rate.md`) before and after.

## Risk

The patch changes GPU selection for platform display devices. A platform
device that has a render node keeps the old same-bus rule. A display-only
platform device on an SoC with a platform GPU still prefers an internal GPU,
which is normally the same one. On a system whose primary GPU is discrete, the
internal-GPU preference may choose a different GPU than the compositor; test on
the target hardware and report it upstream rather than carrying a local
workaround forever.
