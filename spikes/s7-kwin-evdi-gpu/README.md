# S7: render evdi on the GPU in KWin

**Question:** why does KWin 6.7+ composite the evdi output with llvmpipe, and
can a small KWin change make it render the output on the primary GPU?

## Background

evdi creates a `DRM_BUS_PLATFORM` DRM device with a primary node and no
`renderD*` node. KWin 6.7 introduced `GpuManager`, which pairs each display
device with a render device. In `findCompatibleRenderDevice()` a platform
display device is only compatible with a render device on the platform bus.
The dev laptop's GPUs are PCI devices (Intel RPL-S iGPU and an RTX 4050), so
the only candidate left is KWin's udmabuf/llvmpipe software device. KWin then
renders the tablet output on the CPU.

Mutter and wlroots/Aquamarine render on the primary GPU and copy the result
into the virtual output, which is the behavior LibreTab wants. The fix belongs
in KWin's device selection, not in evdi and not in a LibreTab compositor
backend.

## Method

1. Read KWin v6.8.3 `src/core/gpumanager.cpp` and `src/core/renderdevice.cpp`.
2. Patch `findCompatibleRenderDevice()` so a display-only platform device (no
   `DRM_NODE_RENDER`) may pair with any render device, and prefer the internal
   GPU when more than one is available. The patch is vendored in
   `packaging/kwin/`.
3. Build the patched `kwin_wayland` and confirm the evdi card is paired with
   the Intel GPU instead of the software device.
4. Measure the host CPU cost and the evdi commit cadence with the patched and
   stock KWin on the same desktop and evdi module.

## Selection test

`test-gpumanager.cpp` is a throwaway harness that creates a fake display-only
platform device (the shape of an evdi card) and asks the patched
`GpuManager::findCompatibleRenderDevice()` which render device it would pair
with. Build it against a KWin build tree:

```sh
g++ -std=c++23 -O2 -fPIC \
    -I"$KWIN_BUILD/src" -I"$KWIN_SRC/src" -I"$KWIN_BUILD/src/kwin_autogen/include" \
    $(pkg-config --cflags Qt6Gui Qt6Core Qt6DBus vulkan) \
    -DVULKAN_HPP_NO_EXCEPTIONS=1 -DVULKAN_HPP_ASSERT_ON_RESULT=void \
    -DVULKAN_HPP_HANDLES_MOVE_EXCHANGE=1 -DVULKAN_HPP_NO_SPACESHIP_OPERATOR=1 \
    -DVULKAN_HPP_TYPESAFE_CONVERSION=1 \
    test-gpumanager.cpp \
    -L"$KWIN_BUILD/bin" -lkwin $(pkg-config --libs Qt6Gui Qt6Core Qt6DBus) \
    -Wl,-rpath,"$KWIN_BUILD/bin" -o "$KWIN_BUILD/test-gpumanager"
QT_QPA_PLATFORM=offscreen "$KWIN_BUILD/test-gpumanager"
```

The harness needs no DRM master and does not touch the running session. It is
not a substitute for the end-to-end CPU measurement, but it proves that the
patched selection logic picks a hardware device for the evdi-shaped device.

## CPU measurement

`run.sh` is the one-command form; it calls `measure-cpu.sh`, which:

1. builds `evdi_capture` and runs the binary directly (not through
   `cargo run`, whose wrapper a `kill` would leave behind) to hold one evdi
   output;
2. enables that output at 2000x1200@60 and mirrors `eDP-1` onto it, then
   **reads the configuration back** and refuses to continue unless KWin
   reports the output `enabled` and replicating the source;
3. runs one full-screen colour animation (`spin.qml`) for the whole run, and
   measures `kwin_wayland`'s CPU for `duration` seconds with the evdi output on
   and off, alternating, several times;
4. reports the pairwise difference, which is the evdi output's cost. The
   animation costs the compositor ~8% of one core by itself on a 165 Hz panel,
   so an absolute number would say more about the animation than about evdi;
5. prints the `libkwin` the running compositor actually mapped (from
   `/proc/<pid>/maps`), so stock and patched runs cannot be confused, and the
   pixel format and frame cadence evdi reported, so a dead output cannot be
   mistaken for a free one.

```sh
# stock KWin, then restart the session with the private patched binary
# (packaging/kwin/README.md) and repeat
bash spikes/s7-kwin-evdi-gpu/run.sh 30

# longer windows, more pairs
bash spikes/s7-kwin-evdi-gpu/measure-cpu.sh 60 DVI-I-1 eDP-1 3
```

Do not test the patch by keeping the distribution `kwin_wayland` and setting
`LD_LIBRARY_PATH`: that binary has `cap_sys_nice`, so the loader runs in
secure-execution mode and ignores the variable (B-017). The private binary has
no file capabilities and gets `SCHED_RR` from the unit's `LimitRTPRIO=99`.

Measure **unlocked and on AC power**: a locked session makes KWin reject the
output configuration and an idle battery scales the CPU frequency down, and
both produce numbers that look plausible while measuring nothing (B-019). The
script refuses to run while the session is locked; check the power state
yourself.

The script does not need the LibreTab daemon or encoder: it measures the
compositor's per-output cost, which is what the patch changes. The evdi commit
cap (ADR-0026/0027) is a separate measurement.

## Result

Measured on 2026-12-06 on the dev laptop (Intel RPL-S iGPU, NVIDIA RTX 4050,
panel on Intel), KWin 6.8.3.

Selection and rendering, both confirmed:

- Stock KWin 6.8.3, with a fake display-only platform device shaped like evdi,
  chooses `llvmpipe` (`/dev/udmabuf`, software).
- The patched KWin chooses `Intel® Graphics` (`/dev/dri/renderD128`, internal,
  hardware). The NVIDIA GPU is present but not preferred.
- End to end, the patched compositor really does hand evdi GPU-rendered
  frames: evdi reports `ABGR8888` (`AB24`, RGBA byte order) instead of the
  `ARGB8888` (`AR24`) the software path produced, with full-screen damage
  while the output is enabled. Supporting that format in userspace is B-018.

CPU cost with the evdi output enabled, `eDP-1` (1920x1200@165) mirrored onto
`DVI-I-1` (2000x1200@60), a full-screen colour animation, 90 s per window,
on AC, `powersave` governor:

| KWin | evdi output cost | kwin CPU, output on / off |
|---|---|---|
| stock 6.8.3 (llvmpipe) | 10.9% of one core (10.9, 10.9) | 17.9/17.8% on, 7.0/6.9% off |
| patched (internal GPU) | 4.2% of one core (4.6, 2.5, 7.0, 2.7) | 9.5-13.8% on, 6.8-7.4% off |

Both configurations share the same ~7% baseline, so the delta is the evdi
output and nothing else. The GPU path costs about 2.5x less: at 2000x1200 a
llvmpipe output takes a tenth of a core away from the encoder, the GPU path a
few percent. llvmpipe is perfectly repeatable (10.9% in both pairs) while the
GPU path varies between 2.5 and 7% from window to window, so read the patched
figure as "about 4%".

S1's ~17 points are not comparable: that run drove a mostly static desktop at
~50 fps, not a 60 fps full-screen animation. This table is the like-for-like
measurement; S1 is only a sanity check on the order of magnitude.

Short windows overestimate: 30 s windows gave 5-12% because bursts and the
first-enable swapchain/shader setup land inside a sample, so the script now
runs an unmeasured on/off cycle first and 90 s is the recommended window.
Earlier numbers in this file (24.3%/26.1% stock, 18.6%/24.0%/24.7% patched)
were wrong and are kept only in the bug ledger: the session had locked itself,
KWin rejected the mirror with `EACCES`, and the script measured the lockscreen
animation with no evdi output enabled (B-019).

### Re-taking the baseline

Hiding the unit override ends the session the measurement runs from, so the
stock row is taken by hand:

```sh
# 1. in the patched session: hide the override
mv ~/.config/systemd/user/plasma-kwin_wayland.service.d/10-libretab-kwin-patch.conf \
   ~/.config/systemd/user/plasma-kwin_wayland.service.d/10-libretab-kwin-patch.conf.off

# 2. log out and back in, then in the stock session:
cd ~/Projects/libretab
bash spikes/s7-kwin-evdi-gpu/measure-cpu.sh 90 DVI-I-1 eDP-1 2 | tee /tmp/opencode/s7-stock.log

# 3. restore the override and log out and back in
mv ~/.config/systemd/user/plasma-kwin_wayland.service.d/10-libretab-kwin-patch.conf.off \
   ~/.config/systemd/user/plasma-kwin_wayland.service.d/10-libretab-kwin-patch.conf
```

With the override hidden the script prints `distro (maps unreadable, no
LibreTab override)`, which is the expected stock label.

## Recommendation

Carry the patch (ADR-0030) and require it for the KWin path: it is the only way
KWin renders the tablet output on the GPU, the GPU path is what Mutter and
wlroots already do, and at 2000x1200 it takes the output's compositor cost from
~11% of one core to ~4%. Upstream the patch to KWin so it does not have to be
rebased forever.
