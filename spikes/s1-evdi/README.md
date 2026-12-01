# Spike S1: evdi on the dev laptop (KDE Wayland)

**Status: in progress.** Results go into this file, then into `docs/DECISIONS.md`
and the risk table in `docs/ROADMAP.md`.

## Question

Can evdi give us a virtual output on CachyOS + KDE Plasma (Wayland) that:

1. appears in KWin's output list and can be enabled from System Settings,
2. publishes the tablet's exact modes from our generated EDID,
3. lets us capture frames at 1080p60 and at the tablet's native 2000x1200,
4. is stable with hybrid Intel + Nvidia graphics, and
5. costs acceptable CPU for the system-memory copy?

This decides ADR-0003 (evdi, behind `DisplayBackend`) versus falling back to
KWin virtual outputs.

## Method

`probe.c` is throwaway code. It opens an evdi node, connects with an EDID built
by `libretab-display`, prints the mode the kernel negotiates, grabs frames,
writes one frame as PPM (BGRA -> RGB) and reports frame rate, dirty-rect count
and process CPU time.

1. Build evdi from source (do not install):

   ```sh
   git clone --depth 1 https://github.com/DisplayLink/evdi /tmp/opencode/evdi
   cd /tmp/opencode/evdi
   make LLVM=1 CC=clang FLAGS_C="-Wall -Wextra -Wno-error=missing-field-initializers -Wno-unused-parameter" module library
   ```

   The CachyOS kernel is clang-built, so the module must be compiled with
   clang; evdi's stock flags include the GCC-only
   `-Werror=discarded-qualifiers`, hence the `FLAGS_C` override. `pyevdi` needs
   `pybind11` and is not needed here.

2. Load the module with one node ready (root, nothing installed):

   ```sh
   sudo insmod /tmp/opencode/evdi/module/evdi.ko initial_device_count=1
   ```

   `initial_device_count=1` matters: creating a node at runtime
   (`evdi_open_attached_to(NULL)`, or `/sys/devices/evdi/add`) is root-only, so
   a normal user-session daemon cannot add one. Packaging will need a udev rule
   or a small privileged helper.

3. Build an EDID for the tablet modes and check it:

   ```sh
   cargo run -q -p libretab-display --example edid > /tmp/opencode/edid.bin
   edid-decode --check /tmp/opencode/edid.bin
   ```

4. Run the probe for 15 seconds and keep a frame:

   ```sh
   EVDI_DIR=/tmp/opencode/evdi ./run.sh /tmp/opencode/edid.bin 15 /tmp/opencode/frame.ppm
   ```

5. While it runs, check what KWin sees:

   ```sh
   kscreen-doctor -o
   journalctl --user-unit plasma-kwin_wayland --since "2 minutes ago" | tail -40
   ```

6. Repeat with the output enabled and a moving window on it, so `update_ready`
   fires continuously; that is the case that matters for latency and CPU.

7. Unload when done: `sudo rmmod evdi`.

## Environment

- CachyOS, kernel 7.3.6-3-cachyos (clang-built), KDE Plasma on Wayland.
- Intel iGPU + Nvidia RTX 4050 (hybrid), 16 GB RAM.
- evdi 1.15.1, libevdi built from the same checkout.
- Secure Boot off (unsigned module loads).

## Result

Run on 2026-12-01 with KWin 6.8.3, evdi 1.15.1 and the EDID from
`libretab-display`.

**It works, with one architectural caveat.** KWin creates a DrmGpu for the evdi
card, pairs it with its software render device (llvmpipe over `/dev/udmabuf`)
because evdi is a `DRM_BUS_PLATFORM` device without a `renderD` node, and
composites the output on the CPU.

What was observed:

- The output appears as `DVI-I-1`, enabled by default, geometry `1746,0
  2000x1200`, with exactly the EDID modes: `2000x1200@60* !`, `1920x1080@60`,
  `1280x800@60`. The preferred mode is selected automatically.
- Capture is correct: the PPM shows the real Plasma desktop, not garbage.
- Every update is a full frame (100% dirty area), i.e. KWin redraws the whole
  output each flip.
- Sustained rate was ~48-52 fps, not 60, on a mostly static desktop.

| Mode | Frames/s | CPU per grabbed frame | CPU while capturing |
|---|---|---|---|
| 2000x1200 | 48-50 | 3.0-3.6 ms | 13-18% of one core |
| 1920x1080 | 48 | 3.1 ms | 15% of one core |
| 1280x800 | 52 | 2.0 ms | 9% of one core |

`kwin_wayland` itself went from 13% of one core idle to 30% while the evdi
output was driven at 2000x1200, so the compositor side costs about as much as
the copy: roughly 30% of one core in total for display plus capture, before
H.264 encoding.

Stability:

- No crash and no kernel warning over several minutes of streaming; connect and
  disconnect are clean.
- KWin logs `Couldn't find any render device for /dev/dri/card2` when the module
  is loaded, but recovers once the connector is connected.
- **The client must always keep an update request outstanding.** An early probe
  that only called `evdi_request_update` from the `update_ready` handler
  produced `Pageflip timed out! This is a bug in the evdi kernel driver` and no
  frames. Asking for the next update right after each grab fixed it. The real
  backend must do the same.
- Creating a node at runtime is root-only: `/sys/devices/evdi/add` is `0600
  root:root`. Pre-creating nodes with `initial_device_count` works because
  systemd-logind grants the seat user an ACL on `/dev/dri/cardN`.

Not tested here: Intel-only and Nvidia-only configurations, suspend/resume,
KWin restart with the module loaded, and 60 Hz with continuous full-screen
content (e.g. video).

## Recommendation

Keep ADR-0003 (evdi behind `DisplayBackend`): it works on the target desktop,
publishes the tablet's modes and costs ~30% of one core at 2000x1200 before
encoding, which is acceptable on this hardware. Record two consequences:

1. On KDE Wayland the output is composited by llvmpipe, so the compositor cost
   is real. Keep a KWin-native virtual-output backend (the portal/KWin virtual
   monitor path) as a documented fallback if a KWin regression hits again
   (6.7.0 crashed on exactly this path, KDE bug 521668) or if compositor CPU
   becomes a problem.
2. Packaging needs a way to create evdi nodes from the user-session daemon:
   either `options evdi initial_device_count=N` plus unused-node cleanup, or a
   udev rule / privileged helper for `/sys/devices/evdi/add`. Decide this in M2
   before `just dist`.

