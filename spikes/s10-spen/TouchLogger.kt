package sh.libretab.app

import android.util.Log
import android.view.MotionEvent
import android.view.View

/**
 * Spike-only touch/pen logger (spikes/s10-spen).
 *
 * Not part of the product: copy into the app, attach it to the video
 * `SurfaceView` and remove it after the spike. Its job is to answer what a
 * `MotionEvent` actually carries on this tablet before the input wire format
 * is fixed (docs/PROTOCOL.md, "Input mapping").
 *
 * Attach with, inside the `AndroidView` factory in MainActivity:
 *
 *     SurfaceView(context).apply {
 *         setOnTouchListener(TouchLogger())
 *         setOnHoverListener(TouchLogger())
 *     }
 *
 * It must be one instance for both listeners so hover and touch share state;
 * the class is stateless apart from counters, so two instances would also do.
 */
class TouchLogger : View.OnTouchListener, View.OnHoverListener {
    private var moves = 0
    private var count = 0
    private var maxPressure = 0f
    private var tiltMin = Float.MAX_VALUE
    private var tiltMax = -Float.MAX_VALUE
    private var lastSummaryMs = 0L
    private var lastEventMs = 0L

    private fun log(event: MotionEvent, kind: String) {
        val gapUs = if (lastEventMs == 0L) 0 else (event.eventTime - lastEventMs) * 1000
        lastEventMs = event.eventTime
        Log.i(
            TAG,
            "$kind action=${MotionEvent.actionToString(event.actionMasked)}" +
                " tool=${toolName(event)} pointers=${event.pointerCount}" +
                " source=0x${event.source.toString(16)} buttons=0x${event.buttonState.toString(16)}" +
                " meta=0x${event.metaState.toString(16)}" +
                " x=${fmt(event.x)} y=${fmt(event.y)}" +
                " rawX=${fmt(event.rawX)} rawY=${fmt(event.rawY)}" +
                " pressure=${fmt(event.pressure)} size=${fmt(event.size)}" +
                " tilt=${fmt(event.getAxisValue(MotionEvent.AXIS_TILT))}" +
                " orientation=${fmt(event.getAxisValue(MotionEvent.AXIS_ORIENTATION))}" +
                " distance=${fmt(event.getAxisValue(MotionEvent.AXIS_DISTANCE))}" +
                " toolMajor=${fmt(event.getAxisValue(MotionEvent.AXIS_TOOL_MAJOR))}" +
                " history=${event.historySize}" +
                " gapUs=$gapUs" +
                " device=${event.device?.name}" +
                " dtDownUs=${(event.eventTime - event.downTime) * 1000}",
        )
    }

    override fun onTouch(view: View, event: MotionEvent): Boolean {
        val move = event.actionMasked == MotionEvent.ACTION_MOVE
        count++
        maxPressure = maxOf(maxPressure, event.pressure)
        val tilt = event.getAxisValue(MotionEvent.AXIS_TILT)
        if (tilt != 0f) {
            tiltMin = minOf(tiltMin, tilt)
            tiltMax = maxOf(tiltMax, tilt)
        }
        if (!move || moves++ % 20 == 0) {
            log(event, "touch")
            // The spacing between historical samples says how fast the
            // digitizer really runs; the MotionEvent rate alone hides that.
            if (event.historySize > 0) {
                val times = (0 until event.historySize).map { event.getHistoricalEventTime(it) }
                val spacingUs = (times + event.eventTime).zipWithNext { a, b -> (b - a) * 1000 }
                Log.i(TAG, "history spacing us=$spacingUs")
            }
        }
        val now = event.eventTime
        if (lastSummaryMs == 0L) lastSummaryMs = now
        if (now - lastSummaryMs >= 1_000) {
            Log.i(
                TAG,
                "summary events/s=$count pressureMax=${fmt(maxPressure)}" +
                    " tiltRange=${fmt(tiltMin)}..${fmt(tiltMax)}",
            )
            lastSummaryMs = now
            count = 0
            maxPressure = 0f
            tiltMin = Float.MAX_VALUE
            tiltMax = -Float.MAX_VALUE
        }
        // Consume the event for the spike; the product will forward it instead.
        return true
    }

    override fun onHover(view: View, event: MotionEvent): Boolean {
        log(event, "hover")
        return true
    }

    private fun toolName(event: MotionEvent): String = when (event.getToolType(0)) {
        MotionEvent.TOOL_TYPE_FINGER -> "finger"
        MotionEvent.TOOL_TYPE_STYLUS -> "stylus"
        MotionEvent.TOOL_TYPE_MOUSE -> "mouse"
        MotionEvent.TOOL_TYPE_ERASER -> "eraser"
        else -> "other(${event.getToolType(0)})"
    }

    private fun fmt(value: Float): String = String.format("%.3f", value)

    private companion object {
        const val TAG = "LibreTabSpike"
    }
}
