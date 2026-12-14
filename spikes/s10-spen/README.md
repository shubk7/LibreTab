# S10: What the S Pen reports on the Tab S6 Lite

**Status:** open — harness ready, needs a physical pen pass by the maintainer.
**Date:** 2026-12-13.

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
2. In `MainActivity.kt`, inside the `AndroidView` factory, attach the listener:
   `SurfaceView(context).apply { setOnTouchListener(TouchLogger()) }`.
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

_Pending the pen pass._ Fill in a short table: field, reported?, range/units,
notes; plus events/s and any `historySize` values seen.
