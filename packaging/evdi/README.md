# Required evdi build: complete the pageflip at commit

LibreTab's 60 Hz stream needs the compositor to commit at least 60 frames per
second. This patched module is the required Linux build; `just evdi-stock`
builds unmodified evdi only as the measurement baseline. Stock evdi caps a
60 Hz virtual output at ~50 fps on KWin because
`evdi_painter_set_vblank()` defers the pageflip until the client's `grabpix`
copy finishes. KWin schedules the next frame one vblank after the flip
timestamp, so the copy (~2.5 ms) is added to every frame interval instead of
overlapping it (ADR-0026, `docs/bench/2026-12-03-evdi-capture-rate.md`).

`0001-pageflip-at-commit.patch` sends the pageflip at commit instead. The copy
then overlaps the following frame. Measured on 2026-12-03 with a 1920x1200@60
1:1 mirror: steady state ~65 fps (p50 15.4 ms) instead of ~50 fps.

`DisplayPipeline`'s `FrameCadence` gate encodes at most one frame per stream
interval, so the extra capture rate does not over-deliver to the tablet.

## Risk

Upstream defers the flip so the compositor cannot reuse the scanout buffer
while the client copies it. This patch removes that ordering. The copy is much
shorter than a frame interval and no corruption has been observed, but it is a
deliberate deviation from upstream and is not upstreamed. Re-run `just
evdi-rate` and a real stream after any evdi or KWin update.

## Build

Pinned to evdi v1.15.1, tested with kernel 7.3.6-3-cachyos (clang-built) and
KWin 6.8.3.

```
just evdi-patch          # clones v1.15.1 into target/evdi-src if needed
```

The build lands in `target/evdi-patched/`. The script uses `LLVM=1` because a
clang-built kernel rejects GCC's `-mllvm` flags, and it drops the module's
`-Werror` for kernel headers that warn under `-Wextra`.

Manual equivalent:

```
git clone --depth 1 --branch v1.15.1 https://github.com/DisplayLink/evdi.git /tmp/opencode/evdi
cd /tmp/opencode/evdi
patch -p1 < /path/to/packaging/evdi/0001-pageflip-at-commit.patch
make LLVM=1 CC=clang FLAGS_C="-Wall -Wextra -Wno-error=missing-field-initializers -Wno-unused-parameter" module library
```

## Load

Loading a kernel module needs root and is a deliberate step:

```
sudo insmod target/evdi-patched/module/evdi.ko initial_device_count=1
LD_LIBRARY_PATH=target/evdi-patched/library just daemon -- --display evdi
```

`libevdi` must come from the same source as the module; the ioctl ABI is
versioned and the module prints its version on load. Unload with `sudo rmmod
evdi` after the session. Xwayland holds the card once a session has run, and
KWin respawns it too fast for an in-session swap (see
`docs/bench/2026-12-03-evdi-capture-rate.md`), so switch modules right after
a boot or at a logout; never use `rmmod -f`.

## License

`module/evdi_painter.c` is GPL-2.0-only, so this patch is provided under the
same license. It is applied to a separate evdi checkout and is not linked into
LibreTab.

## Why not stock evdi plus a higher-refresh mode?

A 90 Hz virtual output would also give stock evdi enough headroom, but KWin
composites evdi outputs with llvmpipe (evdi has no render node), so the extra
frames cost CPU on every host, and the extra mode is visible in display
settings. The patch keeps the virtual output at the tablet's own mode. ADR-0027
records the decision.
