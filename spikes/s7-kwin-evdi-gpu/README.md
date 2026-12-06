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

`run.sh` is the one-command form: it holds an evdi output with
`evdi_capture`, waits for KWin to publish it, then calls `measure-cpu.sh`.
`measure-cpu.sh` mirrors the laptop panel onto the evdi output, runs a
full-screen animation (`spin.qml`) for 30 s and reports the average
`kwin_wayland` CPU. It prints the `libkwin` the running compositor actually
mapped (from `/proc/<pid>/maps`), so a stock and a patched run cannot be
confused.

```sh
# with the patched evdi module loaded
bash spikes/s7-kwin-evdi-gpu/run.sh 30

# run the private patched KWin, restart the session, then repeat
# (see packaging/kwin/README.md for the PATH override)
bash spikes/s7-kwin-evdi-gpu/run.sh 30
```

Do not test the patch by keeping the distribution `kwin_wayland` and setting
`LD_LIBRARY_PATH`: that binary has `cap_sys_nice`, so the loader runs in
secure-execution mode and ignores the variable. The private binary has no file
capabilities and gets `SCHED_RR` from the unit's `LimitRTPRIO=99`.

The script enables the evdi output at 2000x1200@60, mirrors `eDP-1` onto it and
disables it again when done. It does not need the LibreTab daemon or encoder:
this measures the compositor's per-output cost, which is what the patch
changes. The evdi commit cap (ADR-0026/0027) is a separate measurement.

## Result

Measured on 2026-12-06 on the dev laptop (Intel RPL-S iGPU, NVIDIA RTX 4050,
panel on Intel), KWin 6.8.3, no evdi module loaded:

- Stock KWin 6.8.3, with a fake display-only platform device shaped like evdi,
  chooses `llvmpipe` (`/dev/udmabuf`, software).
- The patched KWin chooses `Intel® Graphics` (`/dev/dri/renderD128`, internal,
  hardware). The NVIDIA GPU is present but not preferred.

The selection test uses the real `GpuManager` from each library, so the patch
fixes the pairing on this hybrid machine without restarting the session.
Evidence (patched build; the stock build ends in `chosen: llvmpipe`):

```
render devices:
  llvmpipe                           path=/dev/udmabuf       internal=0 software=1 drm=0
  NVIDIA GeForce RTX 4050 Laptop GPU path=/dev/dri/renderD129 internal=0 software=0 drm=1
  Intel® Graphics                    path=/dev/dri/renderD128 internal=1 software=0 drm=1
chosen: Intel® Graphics path=/dev/dri/renderD128 internal=1 software=0
```

CPU cost with the evdi output enabled, eDP-1 (1920x1200@165) mirrored onto
DVI-I-1 (2000x1200@60), a full-screen colour animation for 30 s, two runs:

| KWin | `kwin_wayland` CPU |
|---|---|
| stock 6.8.3 (llvmpipe) | 26.1%, 24.3% of one core |
| patched (internal GPU) | pending the session restart |

The stock number is higher than S1's ~17% because this workload drives a
165 Hz source output as well as the 60 Hz evdi output; the patched run uses the
same workload, so the difference is the llvmpipe cost. The evdi commit cap
itself is unchanged (ADR-0026/0027).

## Recommendation

Carry the patch (ADR-0030) and require it for the KWin path. The stock CPU
baseline is recorded above; finish the patched row after a session restart,
then upstream the patch to KWin so it does not have to be rebased forever.
