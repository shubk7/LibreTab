# S10: What the S Pen reports on the Tab S6 Lite

**Status:** answered — pen pass done on the Tab S6 Lite (2026-12-14); see
"Result" for the fields and follow-ups.
**Date:** 2026-12-13, CachyOS, KDE Plasma on Wayland, KWin 6.8.x.

## Question

Before the input wire format is fixed (M4, `docs/PROTOCOL.md` "Input mapping"),
which fields does a `MotionEvent` actually carry on this tablet's digitizer,
and how often?

Specifically:

1. `toolType` for the S Pen (stylus vs. eraser), and for a finger.
2. Whether `getPressure()` is a real range or a constant 1.0, and its
   resolution (the capability advertises `pressure_max = 4096`).
3. Whether `AXIS_TILT` is populated (advertised as `tilt = true`) and its
   range/units.
4. Whether `AXIS_DISTANCE` (hover) is populated, and whether hover events
   reach the view at all (`ACTION_HOVER_MOVE` without touching).
5. `buttonState` bits for the side button (`BUTTON_STYLUS_PRIMARY`) and
   whether a second button (`BUTTON_STYLUS_SECONDARY`) is ever set.
6. Event rate and batching: events/s at rest and while drawing,
   `historySize` > 0 on fast strokes, and the event-time spacing between
   `DOWN`, `MOVE`s and `UP`.

Answers decide whether the pen path needs pressure/tilt/distance fields, how
many buttons to expose, and whether events should be coalesced before sending.

## Method

`TouchLogger.kt` is a spike-only `View.OnTouchListener`; it is not part of the
app build. To run it:

1. Copy `TouchLogger.kt` into `android/app/src/main/java/sh/libretab/app/`.
2. In `MainActivity.kt`, inside the `AndroidView` factory, attach the listeners:
   `SurfaceView(context).apply { setOnTouchListener(TouchLogger()); setOnHoverListener(TouchLogger()) }`.
3. `just android`, then install: `adb -s <serial> install -r android/app/build/outputs/apk/debug/app-debug.apk`.
4. Start the daemon and a stream (`just daemon --display evdi`, `just cli connect`).
5. Clear logcat, then with the S Pen: hover over the screen, tap, draw slow and
   fast strokes, vary pressure, hold the pen tilted, press the side button,
   then repeat with a finger.
6. `adb -s <serial> logcat -d -s LibreTabSpike:* > spikes/s10-spen/logcat.txt`
7. Remove the copied file and the one-line listener change; rebuild.

Keep the log captured with the tablet in the same orientation the stream uses
(landscape), so coordinates line up with the virtual output.

## Result

Pen pass on 2026-12-14 with `sec_e-pen` while streaming at 2000x1200 over
Wi-Fi (2 min first pass, then a 10 s hover pass). Logs: `/tmp/opencode/
spen-logcat.txt` and `spen-logcat2.txt` (not committed; the logger is
reproducible from this directory).

| Field | Reported | Range / units | Notes |
|---|---|---|---|
| `toolType` | yes | `stylus` | device `sec_e-pen`, source `SOURCE_STYLUS` (0x5002); finger is `sec_touchscreen`, 0x1002 |
| `getPressure()` | yes | 0.0 .. 1.0, continuous | real pressure (0.008, 0.035, 0.166, 0.590, 1.0 …), consistent with 4096 levels; `0.0` on `UP`; finger is constant `1.0` |
| `AXIS_TILT` | yes | 0 .. 0.865 | radians from vertical (0.865 rad ≈ 50°), changes with pen angle |
| `AXIS_ORIENTATION` | yes | -3.047 .. 2.961 | radians, full circle; needed with tilt to get X/Y tilt |
| `AXIS_DISTANCE` | yes, **hover only** | 0 .. 111 | 0 in all touch events; ~0.1 mm units (hover range ≈ 11 mm): `HOVER_ENTER` at 94–98, `HOVER_EXIT` at 97–111 |
| `buttonState` | yes | 0x20 = `BUTTON_STYLUS_PRIMARY` | one side button, seen on hover and touch events; never `BUTTON_STYLUS_SECONDARY` (0x40) |
| eraser | no | — | `TOOL_TYPE_ERASER` never reported; the S Pen has no eraser end |
| event rate | — | ~60 MotionEvents/s | each `MOVE` carries **4–8 historical samples** spaced **2–3 ms** (~330–500 positions/s) |
| hover events | yes | `HOVER_ENTER`/`MOVE`/`EXIT` | only reach an `OnHoverListener`; `setOnTouchListener` alone never sees them |
| touch points | not measured | — | only single-finger gestures were made; `dumpsys input` shows the panel as `TOUCH_MT` |

Consequences for the input wire format:

- Forward the historical samples, not just the `MotionEvent` positions: at
  ~60 events/s with 6 samples each, dropping history throws away five sixths
  of the stroke.
- Send pressure as a normalized `u16`; send tilt as `tilt_x`/`tilt_y` in
  degrees derived from `AXIS_TILT` and `AXIS_ORIENTATION` (the host's uinput
  axes are degrees).
- `AXIS_DISTANCE` is only meaningful during hover, its unit is undocumented
  (Samsung reports ~0.1 mm, not the cm Android documents). Treat it as device
  units, use it for "hovering" and a host-side distance mapping, and do not
  present it as centimetres.
- One side button (`BUTTON_STYLUS_PRIMARY`); keep the message field general
  (`buttons` bits) for pens with two.
- No eraser tool on this tablet; keep `tool` in the message for other pens.

