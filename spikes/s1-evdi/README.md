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

_Pending: fill in after the run. Record the negotiated mode, whether KWin lists
the output, frame rate, CPU ms/frame at 1080p60 and 2000x1200, and any kernel or
KWin warnings._

## Recommendation

_Pending._
