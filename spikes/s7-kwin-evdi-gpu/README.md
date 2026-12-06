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

The end-to-end CPU/cadence measurement still needs a session running the
patched `kwin_wayland` with evdi. A second KWin cannot take DRM master on the
same devices while the desktop session is running, so that measurement is a
manual reboot/session-swap step. The expected effect is the removal of the
llvmpipe compositing cost (~17% of one core at 2000x1200 in S1); the evdi
commit cap itself is unchanged (ADR-0026/0027).

## Recommendation

Carry the patch (ADR-0030) and require it for the KWin path. Re-run the CPU
measurement with the patched binary on the next session restart, then upstream
the patch to KWin so it does not have to be rebased forever.
