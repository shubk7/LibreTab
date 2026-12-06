# KWin patch: render display-only platform outputs on a GPU

LibreTab's evdi output is a `DRM_BUS_PLATFORM` DRM device with a primary node
but no render node. KWin 6.7+ pairs display devices with render devices in
`GpuManager::findCompatibleRenderDevice()`. For platform display devices it
only considers render devices on the platform bus. On an x86 hybrid laptop the
GPUs are on the PCI bus, so no hardware candidate exists and KWin falls back to
its udmabuf/llvmpipe software device. The compositor then renders the tablet
output on the CPU (~17% of one core at 2000x1200 in S1; ~11% versus ~4% in
S7's like-for-like measurement).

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

To try it without replacing the system package, install into a private prefix:

```sh
cmake -B build -G Ninja -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="$HOME/.local/kwin-patched" -DBUILD_TESTING=OFF
cmake --build build
cmake --install build
```

The installed `bin/kwin_wayland` has an RPATH to the prefix's `lib`, so it
loads the patched `libkwin`. Do **not** instead keep `/usr/bin/kwin_wayland`
and point `LD_LIBRARY_PATH` at the patched library: that binary has
`cap_sys_nice=ep`, which puts the dynamic loader into secure-execution mode,
where `LD_LIBRARY_PATH` is ignored. The patch lives in `libkwin`, but the
loader picks which `libkwin` to use before any of it runs.

The session's systemd unit starts `kwin_wayland_wrapper`, which resolves
`kwin_wayland` through `PATH`. A user unit override that prepends the private
`bin` directory is enough:

```sh
mkdir -p "$HOME/.config/systemd/user/plasma-kwin_wayland.service.d"
cat > "$HOME/.config/systemd/user/plasma-kwin_wayland.service.d/10-libretab-kwin-patch.conf" <<'EOF'
[Service]
Environment=PATH=%h/.local/kwin-patched/bin:/usr/local/bin:/usr/bin:/bin
EOF
systemctl --user daemon-reload
```

The private binary has no file capabilities, so it is dumpable and the loader
honours environment overrides. It still gets realtime scheduling: the session
unit has `LimitRTPRIO=99`, so `gainRealTime()` can take `SCHED_RR` without
`cap_sys_nice`.

Restart the session (or `systemctl --user restart plasma-kwin_wayland`) and
check that the compositor runs the private binary and library:

```sh
pid=$(pgrep -x kwin_wayland)
readlink "/proc/$pid/exe"
grep -o '/[^ ]*libkwin[^ ]*' "/proc/$pid/maps" | head -1
ps -o cls,rtprio -p "$pid"        # expect RR 1
```

Remove the drop-in and run `systemctl --user daemon-reload` to go back to the
distribution KWin.

## Verify

With evdi loaded, KWin should no longer log

```
Couldn't find any render device for /dev/dri/cardN
```

for the evdi card, and `journalctl` with `QT_LOGGING_RULES` set to
`kwin_core.debug=true;kwin_drm.debug=true` should show the evdi output paired
with the hardware GPU. Measure the commit rate with `just evdi-rate` and the
compositor cost with `bash spikes/s7-kwin-evdi-gpu/run.sh 30`, in a real
session (`docs/bench/2026-12-03-evdi-capture-rate.md`), before and after.

## Risk

The patch changes GPU selection for platform display devices. A platform
device that has a render node keeps the old same-bus rule. A display-only
platform device on an SoC with a platform GPU still prefers an internal GPU,
which is normally the same one. On a system whose primary GPU is discrete, the
internal-GPU preference may choose a different GPU than the compositor; test on
the target hardware and report it upstream rather than carrying a local
workaround forever.
