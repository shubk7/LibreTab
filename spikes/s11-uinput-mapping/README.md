# S11: Mapping a uinput pen/touchscreen onto the virtual output

**Status:** partially answered — device creation and libinput acceptance verified;
the output-mapping half needs a second (evdi) output.
**Date:** 2026-12-14, CachyOS, KDE Plasma on Wayland, KWin 6.8.x.

## Question

M4 needs the tablet's touch and pen to control the virtual output, not the
laptop panel. Three things have to hold:

1. Can the daemon create `/dev/uinput` devices as the seat user, without the
   package asking for root or a hand-written udev rule?
2. Does libinput/KWin accept those synthetic devices as a touchscreen and a
   pen tablet, and which fields must be declared?
3. Where do absolute coordinates land when there is more than one output, and
   how does the host tell KWin to use the evdi output? (`docs/PLATFORMS.md`
   marks this "(verify the exact mechanism in spike S6)".)

## Method

`probe.c` creates one synthetic pen (BTN_TOOL_PEN, ABS_X/Y, ABS_PRESSURE,
ABS_TILT_X/Y, ABS_DISTANCE, INPUT_PROP_DIRECT), emits a single contact at a
given normalized position, removes the device, and the KWin journal is checked
for libinput's verdict. Run: `gcc -O2 -o out/probe probe.c && out/probe pen 5000 5000 1500`.

For question 3, two candidate mechanisms were examined on the running session:

- **Layout geometry:** an absolute device spans the whole logical desktop, so
  the host scales tablet coordinates into the evdi output's rectangle. Ask KWin
  where that rectangle is.
- **Per-device output mapping:** let KWin map the device to one output (that is
  what the "Map to output" setting in the input KCM does) and send coordinates
  relative to that output only.

## Result

1. **Creation as the seat user works.** `/dev/uinput` is `root:root` with a
   `user:<seat>` ACL on this machine (logind `uaccess` or a distro rule), so no
   sudo and no local udev rule were needed. That is machine-specific; a package
   cannot rely on it (see the udev-rule decision below).
2. **libinput rejects a tablet without axis resolution.** With
   `ABS_X`/`ABS_Y` resolution 0 the journal says:
   `libinput bug: missing tablet capabilities: resolution. Ignoring this device.`
   Setting `absinfo.resolution = 100` (units/mm) on both axes makes libinput
   accept the device; the journal message disappears (A/B-tested with otherwise
   identical devices). Pressure, tilt and distance were accepted with their
   usual ranges; nothing else had to be declared.
3. **Output mapping: not yet answered.** KWin exposes per-output geometry in
   plain text through D-Bus: `qdbus6 org.kde.KWin /KWin supportInformation`
   contains, per screen, `Name`, `Enabled`, `Geometry: x,y,WxH` and `Scale`.
   `kscreen-doctor -o` prints the same geometry (ANSI-coloured), while
   `kscreen-doctor --json` has modes only, no positions. There is no D-Bus
   object for input devices or output geometry in this KWin, so the
   "per-device output mapping through D-Bus" guess in `docs/PLATFORMS.md` is at
   best a `kcminputrc` edit plus `reloadConfig`, not an API.
   The decisive test needs a second output: create the evdi output, put it at a
   known offset (extended layout), inject a coordinate and see whether the
   pointer lands on the evdi rectangle or the laptop panel. That needs
   `sudo modprobe evdi initial_device_count=1` on the dev machine (the module is
   not loaded after the reboot).

## Recommendation (provisional)

- Declare `ABS_X`/`ABS_Y` resolution on the pen device (100/mm) and on the
  touchscreen axes; without it libinput silently ignores the tablet.
- Assume absolute coordinates span the **logical desktop** and scale into the
  output rectangle read from `supportInformation`. Keep a manual offset/size
  override in settings for compositors where the query fails, and re-query when
  the mode or layout changes.
- Verify the alternative (write the device's `OutputName` into `kcminputrc`,
  then `reloadConfig`) only if the layout route proves unreliable; it couples
  LibreTab to KConfig internals.
- The package still needs a udev rule (or `uaccess`) for `/dev/uinput` on
  systems without the ACL; that is a maintainer decision because it is a udev
  change.

## Update 2026-12-14: output mapping answered

With two outputs enabled (evdi `DVI-I-1` at `1746,0 2000x1200` next to the
laptop's `eDP-1` at `0,0 1746x1091`):

- `kscreen-doctor --json` **does** carry positions in this kscreen version:
  `pos {x, y}`, `size {width, height}` (already scale-adjusted) and `scale`
  per output. The note in result 3 is wrong.
- KWin's `supportInformation` prints the primary output's `Geometry` and
  `Scale` for every screen — name and refresh rate are per screen, geometry
  and scale are not — so it cannot be used for a second output (B-065).
- `just input-probe` reads the correct rectangle from the JSON, and the kernel
  accepts both devices: udev tags the pen `ID_INPUT_TABLET` and the other
  device `ID_INPUT_TOUCHSCREEN`, both get `ID_INPUT_WIDTH_MM=655` from the
  100 units/mm resolution, and the journal has no libinput complaint.

Recommendation update: read `kscreen-doctor --json`, keep the configured
fallback for compositors without it, and verify that the pointer lands on the
virtual output during a real tablet session.
